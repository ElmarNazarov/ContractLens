//! AI-assisted mapping suggestions and repair candidates (CL-FR-09, CL-FR-27, CL-FR-34,
//! CL-NFR-14; spec §7, §8.3, §11).
//!
//! * Deterministic exact and type-compatible candidates come first
//!   (`contractlens_engine::suggest`); with `useModel` the AI worker may only re-rank them and
//!   add its own candidates and questions. Exact deterministic candidates are never displaced.
//! * Nothing leaves the server unredacted: schema types are redacted here (a port of the
//!   worker's `redact.py`, held to the same canary fixture) before the worker redacts again;
//!   witnesses are reduced to their shape (paths, kinds, which fields differ), never values.
//! * Worker output is untrusted: candidates may cite only evidence the request offered, every
//!   model candidate is type-checked on its own against the pinned schema revisions, the draft
//!   is rendered by the server from the selected candidates, and nothing is stored as a
//!   revision. Contract-weakening proposals are flagged for review and never applied.
//! * A model call needs a configured worker, project consent (`off` | `local` | `external`)
//!   that covers the worker's provider locality, and daily budget; every attempt, denial and
//!   outcome is audited (sizes and counts only, no schema text).
use crate::api::{body, check_text, load, scoped, who};
use crate::auth::{Perm, Principal, require};
use crate::db::new_id;
use crate::problem::{ApiResult, Problem};
use crate::state::St;
use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use contractlens_core::diag::Severity;
use contractlens_core::dsl::{Expr, MappingSpec, PreserveItem, parse_mapping};
use contractlens_core::limits::Limits;
use contractlens_core::schema::{SchemaIr, Ty};
use contractlens_core::typecheck::{CompileInput, compile};
use contractlens_engine::suggest::{self, Candidate, Entry, Evidence, Question};
use regex::Regex;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

// ------------------------------------------------------------------ consent and locality

/// A project's consent to model-backed features, as `PATCH /v1/projects/{id}` sets it:
/// `off` | `local` (only a provider inside the deployment) | `external` (an explicit Owner
/// decision). One type and one reader for every path: `api_policy` owns both.
pub use crate::api_policy::AiConsent as Consent;

/// The one helper every AI path reads consent through: `"off" | "local" | "external"`;
/// the legacy boolean reads `true` as `local` and `false` as `off`. Anything else is off.
pub fn consent(project: &Value) -> Consent {
    crate::api_policy::ai_consent(project)
}

/// Where the worker's provider runs, as the worker reports it on `/health`. A worker that does
/// not report it (or cannot be reached) counts as external: consent is checked before any
/// schema context is sent.
async fn worker_locality(st: &St, url: &str) -> &'static str {
    let r = st
        .http
        .get(format!("{}/health", url.trim_end_matches('/')))
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await;
    let Ok(r) = r else { return "external" };
    if !r.status().is_success() {
        return "external";
    }
    match r.json::<Value>().await {
        Ok(v) if v["locality"] == "local" => "local",
        _ => "external",
    }
}

// ------------------------------------------------------------------ audit and budget

/// The single place provider-call outcomes are recorded: the audit entry, and the bounded
/// `contractlens_provider_calls_total{outcome}` metric (ok | error | denied | budget; the budget
/// refusal itself is counted by the quota module). Attempts carry no outcome and only audit.
async fn record(
    st: &St,
    pid: &str,
    p: &Principal,
    action: &str,
    target: &str,
    details: Value,
) -> ApiResult<()> {
    match details["outcome"].as_str() {
        None | Some("budget_exceeded") => {}
        Some("ok" | "scope_mismatch") => crate::metrics::provider_call("ok"),
        Some(o) if o.starts_with("denied") || o == "redaction_refused" => {
            crate::metrics::provider_call("denied")
        }
        Some(_) => crate::metrics::provider_call("error"),
    }
    st.audit(pid, p, action, target, details).await
}

/// Take one model call from the project's daily budget. The budget is the project quota
/// `maxModelCallsPerDay` (instance default, operator override per project), counted
/// atomically in the quota document, so concurrent requests cannot overshoot it.
async fn take_budget(st: &St, pid: &str) -> ApiResult<()> {
    crate::quota::charge_model_call(st, pid).await
}

// ------------------------------------------------------------------ redaction

static SECRETISH: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r"(?i)\b(?:api[_-]?key|secret|token|password|passwd)\b\s*[:=]\s*\S+",
        r"\b[A-Za-z0-9+/]{32,}={0,2}\b",
        r"\b[\w.+-]+@[\w-]+\.[\w.]+\b",
        r"\b(?:\d[ -]?){13,19}\b",
        r"\bAKIA[0-9A-Z]{16}\b",
    ]
    .iter()
    .map(|p| Regex::new(p).expect("redaction pattern"))
    .collect()
});
const KEEP_ANNOTATIONS: [&str; 4] = ["unit", "dimension", "meaning", "identity"];
const STRUCTURAL_KEYS: [&str; 9] = [
    "min",
    "max",
    "precision",
    "scale",
    "maxFractionDigits",
    "minLen",
    "maxLen",
    "unique",
    "closed",
];
const TEXT_KEYS: [&str; 4] = ["namespace", "format", "name", "reason"];
const MAX_DEPTH: usize = 16;
const MAX_FIELDS: usize = 2000;

/// Mask secret-like substrings (key=value secrets, long tokens, e-mails, card numbers,
/// access keys); returns the masked text and the number of masks.
pub fn mask(s: &str) -> (String, usize) {
    let mut out = s.to_string();
    let mut n = 0;
    for rx in SECRETISH.iter() {
        let k = rx.find_iter(&out).count();
        if k > 0 {
            out = rx.replace_all(&out, "[REDACTED]").into_owned();
            n += k;
        }
    }
    (out, n)
}

/// Server-side port of `services/ai-worker/src/contractlens_ai/redact.py`: only structure
/// leaves (field names, kinds, bounds, enum labels, reviewed unit/dimension/meaning/identity);
/// PII fields are reduced to their kind; defaults, source locations and regex patterns are
/// dropped; free text is masked. Both implementations are held to
/// `services/ai-worker/tests/fixtures/privacy-canaries.json`.
#[derive(Default)]
pub struct Redactor {
    pub count: usize,
    fields: usize,
}

impl Redactor {
    pub fn text(&mut self, s: &str) -> String {
        let (out, n) = mask(s);
        self.count += n;
        out.chars().take(200).collect()
    }

    /// Mask every string (and key) of a JSON document, without truncation.
    pub fn strings(&mut self, v: &Value) -> Value {
        match v {
            Value::String(s) => {
                let (o, n) = mask(s);
                self.count += n;
                Value::String(o)
            }
            Value::Array(a) => Value::Array(a.iter().map(|x| self.strings(x)).collect()),
            Value::Object(o) => Value::Object(
                o.iter()
                    .map(|(k, x)| {
                        let (k2, n) = mask(k);
                        self.count += n;
                        (k2, self.strings(x))
                    })
                    .collect(),
            ),
            other => other.clone(),
        }
    }

    pub fn ty(&mut self, t: &Value, depth: usize) -> Result<Value, String> {
        if depth > MAX_DEPTH {
            return Err("schema too deep".into());
        }
        let Some(k) = t.get("kind").and_then(Value::as_str) else {
            return Err("invalid schema type".into());
        };
        let mut out = serde_json::Map::new();
        out.insert("kind".into(), json!(self.text(k)));
        for key in STRUCTURAL_KEYS {
            match t.get(key) {
                Some(v @ (Value::Bool(_) | Value::Number(_))) => {
                    out.insert(key.into(), v.clone());
                }
                Some(Value::String(s)) => {
                    out.insert(key.into(), json!(self.text(s)));
                }
                _ => {}
            }
        }
        for key in TEXT_KEYS {
            if let Some(Value::String(s)) = t.get(key) {
                out.insert(key.into(), json!(self.text(s)));
            }
        }
        if t.get("pattern").is_some() {
            self.count += 1;
        }
        if k == "enum" {
            let vals: Vec<Value> = t["values"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|v| {
                            let s = match v {
                                Value::String(s) => s.clone(),
                                other => other.to_string(),
                            };
                            json!(self.text(&s))
                        })
                        .collect()
                })
                .unwrap_or_default();
            out.insert(
                "values".into(),
                Value::Array(vals.into_iter().take(500).collect()),
            );
        }
        if k == "record" {
            let mut fs = vec![];
            for f in t["fields"].as_array().cloned().unwrap_or_default() {
                self.fields += 1;
                if self.fields > MAX_FIELDS {
                    return Err("schema too large".into());
                }
                let ann = f.get("annotations").cloned().unwrap_or(Value::Null);
                let pii = ann["pii"] == json!(true) || f["pii"] == json!(true);
                let name = match f.get("name") {
                    Some(Value::String(s)) => s.clone(),
                    Some(other) => other.to_string(),
                    None => String::new(),
                };
                let mut field = serde_json::Map::new();
                field.insert("name".into(), json!(self.text(&name)));
                field.insert(
                    "required".into(),
                    json!(f["required"].as_bool().unwrap_or(false)),
                );
                field.insert(
                    "nullable".into(),
                    json!(f["nullable"].as_bool().unwrap_or(false)),
                );
                if pii {
                    let kind = match f["type"]["kind"].as_str() {
                        Some(k) => self.text(k),
                        None => "opaque".into(),
                    };
                    field.insert("type".into(), json!({"kind": kind}));
                    field.insert("pii".into(), json!(true));
                    self.count += 1;
                } else {
                    field.insert("type".into(), self.ty(&f["type"], depth + 1)?);
                    let mut kept = serde_json::Map::new();
                    if let Some(a) = ann.as_object() {
                        for (key, v) in a {
                            if KEEP_ANNOTATIONS.contains(&key.as_str()) {
                                let v = match v {
                                    Value::String(s) => json!(self.text(s)),
                                    // Nested annotation values may carry free text too.
                                    other => self.strings(other),
                                };
                                kept.insert(key.clone(), v);
                            }
                        }
                    }
                    if !kept.is_empty() {
                        field.insert("annotations".into(), Value::Object(kept));
                    }
                }
                fs.push(Value::Object(field));
            }
            out.insert("fields".into(), Value::Array(fs));
        }
        if k == "vector" {
            out.insert("item".into(), self.ty(&t["item"], depth + 1)?);
        }
        Ok(Value::Object(out))
    }
}

// ------------------------------------------------------------------ resolution and checks

/// A resolved entity reference: schema name, pinned revision, schema IR and entity type.
struct Side {
    reference: String,
    schema: String,
    revision: String,
    ir: SchemaIr,
    ty: Ty,
}

async fn resolve(st: &St, pid: &str, r: &str, rev: Option<&str>) -> ApiResult<Side> {
    let (name, e) = r
        .split_once('#')
        .map(|(a, b)| (a, Some(b)))
        .unwrap_or((r, None));
    let schemas = st
        .db
        .list("schema", Some(pid), None, 10_000)
        .await
        .map_err(Problem::internal)?;
    let s = schemas
        .iter()
        .find(|s| s["name"] == name)
        .ok_or_else(|| Problem::invalid(format!("schema '{name}' does not exist")))?;
    let rid = rev
        .map(String::from)
        .unwrap_or_else(|| s["latestRevisionId"].as_str().unwrap_or("").to_string());
    let doc = load(st, "schema_revision", &rid).await?;
    if doc["schemaId"] != s["id"] {
        return Err(Problem::invalid(format!(
            "revision {rid} does not belong to schema '{name}'"
        )));
    }
    let ir: SchemaIr = serde_json::from_value(doc["ir"].clone()).map_err(Problem::internal)?;
    let ty = ir.resolve_entity(e).map_err(Problem::invalid)?;
    Ok(Side {
        reference: r.to_string(),
        schema: name.to_string(),
        revision: rid,
        ir,
        ty,
    })
}

fn ptr(s: &str) -> String {
    s.replace('~', "~0").replace('/', "~1")
}

fn field_paths(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Object(o) => {
            if o.get("op") == Some(&json!("field"))
                && let Some(p) = o.get("path").and_then(Value::as_str)
                && !out.iter().any(|x| x == p)
            {
                out.push(p.to_string());
            }
            o.values().for_each(|x| field_paths(x, out));
        }
        Value::Array(a) => a.iter().for_each(|x| field_paths(x, out)),
        _ => {}
    }
}

/// Source references of an expression: schema, pinned revision, path and the importer's
/// source location of every field it reads (`exists: false` for paths the schema lacks).
fn source_refs(expr: &Expr, src: &Side) -> Vec<Value> {
    let mut paths = vec![];
    field_paths(&serde_json::to_value(expr).expect("expr"), &mut paths);
    paths
        .iter()
        .map(|p| {
            let mut cur = Some(&src.ty);
            let mut loc = None;
            for seg in p.split('.') {
                let f = match cur {
                    Some(Ty::Record { fields, .. }) => fields.iter().find(|f| f.name == seg),
                    _ => None,
                };
                cur = f.map(|f| &f.ty);
                loc = f.and_then(|f| f.source.clone());
                if f.is_none() {
                    break;
                }
            }
            json!({"schema": src.schema, "schemaRevisionId": src.revision, "path": p, "exists": cur.is_some(), "loc": loc})
        })
        .collect()
}

/// Type-check one candidate on its own: errors located under its target's mapping entry.
fn check_candidate(src: &Side, tgt: &Side, target: &str, expr: &Expr) -> Value {
    let spec = json!({
        "apiVersion": "contractlens.io/v1", "source": src.reference, "target": tgt.reference,
        "mode": "preserve_selected", "mapping": {target: expr},
    });
    let spec: MappingSpec = match serde_json::from_value(spec) {
        Ok(s) => s,
        Err(e) => {
            return json!({"ok": false, "diagnostics": [{"code": "DSL_SHAPE", "severity": "error", "message": e.to_string(), "path": format!("/mapping/{}", ptr(target))}]});
        }
    };
    let (_, diags) = compile(&CompileInput {
        spec: &spec,
        source: &src.ir,
        target: &tgt.ir,
    });
    let at = format!("/mapping/{}", ptr(target));
    let mine: Vec<Value> = diags
        .iter()
        .filter(|d| d.path == at || d.path.starts_with(&format!("{at}/")))
        .map(|d| serde_json::to_value(d).expect("diag"))
        .collect();
    let ok = !mine.iter().any(|d| d["severity"] == json!(Severity::Error));
    json!({"ok": ok, "diagnostics": mine})
}

/// Contract-weakening differences of `next` against `prev` (conservative: any change to a
/// domain rule, a preserved path, the loss policy, the complement or the mode counts).
pub fn weakenings(prev: &MappingSpec, next: &MappingSpec) -> Vec<String> {
    let mut out = vec![];
    if next.mode != prev.mode {
        out.push(format!(
            "mode changes from {:?} to {:?}",
            prev.mode, next.mode
        ));
    }
    let added: Vec<&String> = next
        .loss_policy
        .allow
        .iter()
        .filter(|a| !prev.loss_policy.allow.contains(a))
        .collect();
    if !added.is_empty() {
        out.push(format!("lossPolicy.allow adds {added:?}"));
    }
    let dropped: Vec<&String> = prev
        .loss_policy
        .prohibited
        .iter()
        .filter(|a| !next.loss_policy.prohibited.contains(a))
        .collect();
    if !dropped.is_empty() {
        out.push(format!("lossPolicy.prohibited drops {dropped:?}"));
    }
    if next.loss_policy.complement != prev.loss_policy.complement {
        out.push("lossPolicy.complement changes".into());
    }
    if next.complement != prev.complement {
        out.push("complement changes".into());
    }
    if next.domain != prev.domain {
        out.push("domain rules change".into());
    }
    if next.target_domain != prev.target_domain {
        out.push("targetDomain rules change".into());
    }
    for (t, e) in &next.mapping {
        let v = serde_json::to_value(e).expect("expr");
        if prev.mapping.get(t) != Some(e) && declares_loss(&v) {
            out.push(format!("mapping '{t}' declares loss (filter or fold)"));
        }
    }
    for w in contractlens_core::weakening::diff(Some(prev), next) {
        use contractlens_core::weakening::WeakeningKind as K;
        if matches!(
            w.kind,
            K::RelationRemoved | K::RelationChanged | K::InvariantRemoved | K::InvariantChanged
        ) {
            out.push(w.detail);
        }
    }
    let specs = |s: &MappingSpec| -> BTreeMap<String, (Option<Vec<Vec<String>>>, Option<String>)> {
        s.preserve
            .iter()
            .map(PreserveItem::spec)
            .map(|p| (p.path, (p.equiv, p.tolerance)))
            .collect()
    };
    let (a, b) = (specs(prev), specs(next));
    for (path, rel) in &a {
        match b.get(path) {
            None => out.push(format!("preserve drops '{path}'")),
            Some(r) if r != rel => out.push(format!(
                "preserve '{path}' gains or changes an equivalence or tolerance"
            )),
            _ => {}
        }
    }
    for (path, rel) in &b {
        if !a.contains_key(path) && (rel.0.is_some() || rel.1.is_some()) {
            out.push(format!(
                "preserve '{path}' declares an equivalence or tolerance"
            ));
        }
    }
    out
}

/// Whether an expression declares loss (`filter` and `fold` carry a `loss` declaration).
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

fn baseline(src: &str, tgt: &str) -> MappingSpec {
    serde_json::from_value(json!({"apiVersion": "contractlens.io/v1", "source": src, "target": tgt, "mode": "preserve_selected", "mapping": {}}))
        .expect("baseline spec")
}

fn evidence_set(e: &[Evidence]) -> BTreeSet<(String, String)> {
    e.iter()
        .map(|x| (x.kind.clone(), x.reference.clone()))
        .collect()
}

/// Model-cited evidence: every item must be one the request offered.
fn cited(v: &Value, catalog: &BTreeSet<(String, String)>) -> Result<Vec<Evidence>, String> {
    let mut out = vec![];
    for e in v.as_array().cloned().unwrap_or_default() {
        let (Some(k), Some(r)) = (e["kind"].as_str(), e["ref"].as_str()) else {
            return Err("malformed evidence item".into());
        };
        if !catalog.contains(&(k.to_string(), r.to_string())) {
            return Err(format!(
                "cites evidence {k}:{r} that the request did not offer"
            ));
        }
        out.push(Evidence::new(k, r));
    }
    Ok(out)
}

fn confidence(v: &Value) -> Option<f64> {
    v.as_f64()
        .filter(|c| c.is_finite() && (0.0..=1.0).contains(c))
}

fn clip(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// Model questions: bounded, about a field of the request (or nothing), masked.
fn model_questions(v: &Value, fields: &BTreeSet<String>) -> Vec<Question> {
    let mut red = Redactor::default();
    v.as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|q| {
            let text = q["text"].as_str()?.trim();
            let about = q["about"].as_str().unwrap_or("");
            if text.is_empty() || (!about.is_empty() && !fields.contains(about)) {
                return None;
            }
            Some(Question {
                about: about.into(),
                text: clip(&red.text(&clip(text, 500)), 500),
            })
        })
        .take(50)
        .collect()
}

// ------------------------------------------------------------------ the worker call

/// Call the AI worker; every failure is a fixed outcome that never echoes worker content.
async fn call_worker(st: &St, url: &str, path: &str, req: &Value) -> Result<Value, &'static str> {
    let mut call = st
        .http
        .post(format!("{}{path}", url.trim_end_matches('/')))
        .json(req);
    if let Some(tok) = &st.ai_worker_token {
        call = call.bearer_auth(tok);
    }
    let r = call.send().await.map_err(|_| "transport_error")?;
    match r.status().as_u16() {
        200 => {}
        403 => return Err("denied_by_worker"),
        503 => return Err("provider_unavailable"),
        _ => return Err("provider_error"),
    }
    let v: Value = r.json().await.map_err(|_| "unusable")?;
    if !v.is_object() {
        return Err("unusable");
    }
    Ok(v)
}

fn gateway(outcome: &str) -> Problem {
    Problem::new(
        StatusCode::BAD_GATEWAY,
        "INTERNAL_ERROR",
        format!("AI worker failed ({outcome})"),
    )
}

/// Everything a model call needs, after consent, locality and budget were checked.
struct ModelGate {
    url: String,
    locality: &'static str,
    consent: Consent,
}

async fn model_gate(
    st: &St,
    p: &Principal,
    pid: &str,
    proj: &Value,
    action: &str,
    target: &str,
) -> ApiResult<ModelGate> {
    let Some(url) = st.cfg.ai_worker_url.clone() else {
        record(
            st,
            pid,
            p,
            action,
            target,
            json!({"outcome": "denied_provider_off"}),
        )
        .await?;
        return Err(Problem::denied("the model provider is off on this server"));
    };
    let c = consent(proj);
    if c == Consent::Off {
        record(
            st,
            pid,
            p,
            action,
            target,
            json!({"outcome": "denied_consent", "consent": "off"}),
        )
        .await?;
        return Err(Problem::denied(
            "the project has not consented to model-backed suggestions",
        ));
    }
    let locality = worker_locality(st, &url).await;
    if locality == "external" && c != Consent::External {
        record(
            st,
            pid,
            p,
            action,
            target,
            json!({"outcome": "denied_locality", "consent": c.as_str(), "locality": locality}),
        )
        .await?;
        return Err(Problem::denied(
            "the AI worker's provider is external (or does not report its locality), and the project consented to local providers only",
        ));
    }
    if let Err(e) = take_budget(st, pid).await {
        record(
            st,
            pid,
            p,
            action,
            target,
            json!({"outcome": "budget_exceeded", "consent": c.as_str(), "locality": locality}),
        )
        .await?;
        return Err(e);
    }
    Ok(ModelGate {
        url,
        locality,
        consent: c,
    })
}

// ------------------------------------------------------------------ suggestions

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SuggestReq {
    /// Source entity: `schema#Entity` (latest revision of the schema).
    source: String,
    /// Target entity: `schema#Entity`.
    target: String,
    /// Ask the AI worker to re-rank candidates and add its own (consent and budget apply).
    #[serde(default)]
    use_model: bool,
}

/// A candidate of the response, before ranking: deterministic or model.
struct Cand {
    c: Candidate,
    /// Position in the model's ranking (lower first), if the model ranked it.
    model_rank: Option<u32>,
    confidence: Option<f64>,
    check: Value,
}

/// Draft a mapping: typed candidates (DSL AST with evidence and source refs), questions and a
/// rendered draft that is type-checked but never stored (CL-FR-09, CL-FR-34).
pub(crate) async fn suggest_mapping(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
    raw: Bytes,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    let (m, proj) = scoped(&st, &p, "mapping", &id, Perm::Write).await?;
    let b: SuggestReq = body(&raw)?;
    let pid = m["projectId"].as_str().unwrap_or("").to_string();
    let src = resolve(&st, &pid, &b.source, None).await?;
    let tgt = resolve(&st, &pid, &b.target, None).await?;
    let det = suggest::candidates(&src.ty, &tgt.ty);
    let catalog = suggest::evidence_catalog(&src.ty, &tgt.ty);
    let target_fields: Vec<String> = match &tgt.ty {
        Ty::Record { fields, .. } => fields.iter().map(|f| f.name.clone()).collect(),
        _ => vec![],
    };
    let mut fields: BTreeSet<String> = target_fields.iter().cloned().collect();
    if let Ty::Record { fields: sf, .. } = &src.ty {
        fields.extend(sf.iter().map(|f| f.name.clone()));
    }
    let sid = new_id("sug");
    let mut cands: Vec<Cand> = det
        .candidates
        .iter()
        .map(|c| Cand {
            check: check_candidate(&src, &tgt, &c.target, &c.expr),
            c: c.clone(),
            model_rank: None,
            confidence: None,
        })
        .collect();
    let mut questions = det.questions.clone();
    let mut rejected: Vec<Value> = vec![];
    let mut notes: Vec<String> = vec![];
    let mut scope_diags: Vec<Value> = vec![];
    let mut weakened: Vec<String> = vec![];
    let (mut provider, mut locality, mut redactions) = (json!("off"), json!(null), 0usize);

    if b.use_model {
        let gate = model_gate(&st, &p, &pid, &proj, "mapping.suggest.model", &id).await?;
        // Only redacted structure leaves the service: never sample values.
        let mut red = Redactor::default();
        let as_json = |t: &Ty| serde_json::to_value(t).expect("ty");
        let types = red
            .ty(&as_json(&src.ty), 0)
            .and_then(|s| red.ty(&as_json(&tgt.ty), 0).map(|t| (s, t)));
        let (rs, rt) = match types {
            Ok(x) => x,
            Err(e) => {
                record(
                    &st,
                    &pid,
                    &p,
                    "mapping.suggest.model",
                    &id,
                    json!({"outcome": "redaction_refused", "suggestionId": sid}),
                )
                .await?;
                return Err(Problem::invalid(format!(
                    "schema context cannot be sent to the model: {e}"
                )));
            }
        };
        let offered: Vec<Value> = det
            .candidates
            .iter()
            .enumerate()
            .map(|(i, c)| {
                json!({"id": format!("d{}", i + 1), "target": c.target, "source": c.source, "expr": c.expr,
                       "rank": c.rank, "exact": c.exact, "rationale": c.rationale, "evidence": c.evidence})
            })
            .collect();
        let req = json!({
            "source": {"ref": red.strings(&json!(b.source)), "type": rs},
            "target": {"ref": red.strings(&json!(b.target)), "type": rt},
            "candidates": red.strings(&json!(offered)),
            "evidence": red.strings(&json!(catalog)),
            "questions": red.strings(&json!(det.questions)),
            "policy": {"allowExternal": gate.consent == Consent::External},
        });
        let bytes = req.to_string().len();
        record(&st, &pid, &p, "mapping.suggest.model.attempt", &id, json!({"suggestionId": sid, "bytesSent": bytes, "consent": gate.consent.as_str(), "locality": gate.locality, "redactions": red.count})).await?;
        let v = match call_worker(&st, &gate.url, "/v1/suggest", &req).await {
            Ok(v) => v,
            Err(outcome) => {
                record(
                    &st,
                    &pid,
                    &p,
                    "mapping.suggest.model",
                    &id,
                    json!({"suggestionId": sid, "outcome": outcome, "bytesSent": bytes}),
                )
                .await?;
                return Err(gateway(outcome));
            }
        };
        provider = v["provider"].clone();
        locality = json!(gate.locality);
        redactions = red.count;
        let cat = evidence_set(&catalog);
        // Re-ranking of the deterministic candidates (ids d1..dn).
        for (i, r) in v["ranking"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .enumerate()
        {
            let idx = r["id"]
                .as_str()
                .and_then(|s| s.strip_prefix('d'))
                .and_then(|n| n.parse::<usize>().ok())
                .filter(|n| *n >= 1 && *n <= cands.len());
            match idx {
                Some(n) if cands[n - 1].c.origin == "deterministic" => {
                    let c = &mut cands[n - 1];
                    c.model_rank = Some(r["rank"].as_u64().unwrap_or(i as u64 + 1) as u32);
                    c.confidence = confidence(&r["confidence"]);
                }
                _ => notes.push(format!(
                    "ignored a ranking entry for an unknown candidate {}",
                    r["id"]
                )),
            }
        }
        // Model candidates: in scope, citing offered evidence, and type-checked on their own.
        let mut model: Vec<Value> = v["candidates"].as_array().cloned().unwrap_or_default();
        // A worker may return a whole mapping document instead: its entries become model
        // candidates, its scope is compared with the request, and contract-weakening
        // declarations are flagged (never applied).
        if let Some(d) = v["draft"].as_str() {
            match parse_mapping(d, &Limits::for_mappings()) {
                Err(_) => rejected.push(json!({"target": null, "code": "UNUSABLE_DRAFT", "reason": "the model's mapping document does not parse"})),
                Ok((spec, _)) => {
                    let same = |r: &contractlens_core::dsl::SchemaRef, want: &str| {
                        let (n, e) = want.split_once('#').map(|(a, b)| (a, Some(b))).unwrap_or((want, None));
                        r.schema() == n && (e.is_none() || r.entity() == e)
                    };
                    if !same(&spec.source, &b.source) || !same(&spec.target, &b.target) {
                        scope_diags.push(json!({"code": "SUGGESTION_SCOPE_MISMATCH", "severity": "error", "path": "/source",
                            "message": format!("the model's draft maps {} -> {}, not the requested {} -> {}; its entries were rejected", spec.source.schema(), spec.target.schema(), b.source, b.target)}));
                        rejected.push(json!({"target": null, "code": "SUGGESTION_SCOPE_MISMATCH", "reason": "the model's draft names another source or target"}));
                    } else {
                        weakened.extend(weakenings(&baseline(&b.source, &b.target), &spec));
                        for (t, e) in &spec.mapping {
                            model.push(json!({"target": t, "expr": e, "evidence": [], "rationale": "entry of the model's mapping document"}));
                        }
                    }
                }
            }
        }
        for (i, mc) in model.iter().enumerate().take(200) {
            let target = mc["target"].as_str().unwrap_or("").to_string();
            let reject = |code: &str, reason: String| json!({"target": target, "code": code, "reason": reason});
            if !target_fields.contains(&target) {
                rejected.push(reject(
                    "UNKNOWN_TARGET",
                    "the target is not a field of the requested target entity".into(),
                ));
                continue;
            }
            let evidence = match cited(&mc["evidence"], &cat) {
                Ok(e) => e,
                Err(why) => {
                    rejected.push(reject("EVIDENCE_NOT_OFFERED", why));
                    continue;
                }
            };
            if declares_loss(&mc["expr"]) {
                weakened.push(format!("a model candidate for '{target}' declares loss"));
                rejected.push(reject(
                    "WEAKENS_CONTRACT",
                    "the candidate declares loss (filter or fold); loss needs an explicit, reviewed change".into(),
                ));
                continue;
            }
            let expr: Expr = match serde_json::from_value(mc["expr"].clone()) {
                Ok(e) => e,
                Err(e) => {
                    rejected.push(reject(
                        "DSL_SHAPE",
                        format!("not a DSL expression: {}", clip(&e.to_string(), 200)),
                    ));
                    continue;
                }
            };
            let check = check_candidate(&src, &tgt, &target, &expr);
            if check["ok"] != json!(true) {
                rejected.push(json!({"target": target, "code": "TYPE_CHECK_FAILED", "reason": "the candidate does not type-check against the requested schemas", "diagnostics": check["diagnostics"]}));
                continue;
            }
            let mut ps = vec![];
            field_paths(&serde_json::to_value(&expr).expect("expr"), &mut ps);
            cands.push(Cand {
                c: Candidate {
                    target: target.clone(),
                    source: ps.join(", "),
                    expr,
                    origin: "model".into(),
                    rank: 0,
                    score: 0,
                    exact: false,
                    rationale: clip(mc["rationale"].as_str().unwrap_or("model candidate"), 300),
                    evidence,
                },
                model_rank: mc["rank"]
                    .as_u64()
                    .map(|r| r as u32)
                    .or(Some(1000 + i as u32)),
                confidence: confidence(&mc["confidence"]),
                check,
            });
        }
        questions.extend(model_questions(&v["questions"], &fields));
        for n in v["notes"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .take(20)
        {
            if let Some(s) = n.as_str() {
                notes.push(clip(s, 300));
            }
        }
        record(&st, &pid, &p, "mapping.suggest.model", &id, json!({
            "suggestionId": sid, "outcome": if scope_diags.is_empty() { "ok" } else { "scope_mismatch" }, "bytesSent": bytes,
            "modelCandidates": cands.iter().filter(|c| c.c.origin == "model").count(), "rejected": rejected.len(),
            "weakensContract": !weakened.is_empty(), "provider": provider,
        })).await?;
    }

    // Rank per target field: exact deterministic candidates stay first, then the model's
    // order, then the deterministic order. Select the best candidate that type-checks.
    let mut out_cands = vec![];
    let mut entries: Vec<(String, Expr, String)> = vec![];
    let mut todos = vec![];
    for t in &target_fields {
        let mut mine: Vec<&mut Cand> = cands.iter_mut().filter(|c| &c.c.target == t).collect();
        mine.sort_by_key(|c| {
            (
                !(c.c.exact && c.c.origin == "deterministic"),
                c.model_rank.is_none(),
                c.model_rank.unwrap_or(0),
                c.c.origin != "deterministic",
                c.c.rank,
            )
        });
        let pick = mine
            .iter()
            .position(|c| c.check["ok"] == json!(true))
            .or(if mine.is_empty() { None } else { Some(0) });
        for (i, c) in mine.iter_mut().enumerate() {
            c.c.rank = i as u32 + 1;
            let mut v = serde_json::to_value(&c.c).expect("candidate");
            v["sourceRefs"] = json!(source_refs(&c.c.expr, &src));
            v["typeCheck"] = c.check.clone();
            v["selected"] = json!(Some(i) == pick);
            if let Some(x) = c.confidence {
                v["confidence"] = json!(x);
            }
            if Some(i) == pick {
                entries.push((
                    t.clone(),
                    c.c.expr.clone(),
                    format!(
                        "{t} <- {} [{}{}]: {}",
                        c.c.source,
                        c.c.origin,
                        if c.c.origin == "deterministic" {
                            format!(", name score {}", c.c.score)
                        } else {
                            String::new()
                        },
                        c.c.rationale
                    ),
                ));
            }
            out_cands.push(v);
        }
        if mine.is_empty() {
            todos.push(format!("{t}: no candidate"));
        }
    }
    let header: Vec<&str> = if b.use_model {
        vec![
            "Draft assembled from deterministic and model candidates (origin noted per entry).",
            "Untrusted until `contractlens check` and `contractlens verify` pass; review before approval.",
        ]
    } else {
        vec![
            "Draft generated deterministically (no model). Every line is a suggestion: run",
            "`contractlens check` and `contractlens verify`, then review before approval.",
        ]
    };
    let rendered: Vec<Entry> = entries
        .iter()
        .map(|(t, e, n)| Entry {
            target: t,
            expr: e,
            note: n.clone(),
        })
        .collect();
    let draft = suggest::render(
        &header,
        &b.source,
        &b.target,
        &det.preserve,
        &rendered,
        &todos,
        &questions,
    );
    // The draft is checked against exactly the schema revisions the candidates came from.
    let pins: BTreeMap<String, String> = [
        (src.schema.clone(), src.revision.clone()),
        (tgt.schema.clone(), tgt.revision.clone()),
    ]
    .into_iter()
    .collect();
    let mut type_check = match check_text(&st, &pid, &draft, &pins).await {
        Ok(c) => json!({"ok": c["ok"], "diagnostics": c["diagnostics"]}),
        Err(e) => json!({"ok": false, "message": e.message, "diagnostics": e.fields}),
    };
    if !scope_diags.is_empty() {
        type_check["ok"] = json!(false);
        if let Some(d) = type_check["diagnostics"].as_array_mut() {
            d.extend(scope_diags);
        }
    }
    weakened.sort();
    weakened.dedup();
    let origin = if b.use_model {
        "model"
    } else {
        "deterministic"
    };
    // Provenance: the draft's digest is recorded so that a revision citing this suggestion
    // gets its origin from the server, never from the client.
    let draft_digest =
        crate::api_provenance::record_suggestion(&st, &p, &m, &sid, origin, &draft, &provider)
            .await?;
    Ok(Json(json!({
        "suggestionId": sid,
        "draftDigest": draft_digest,
        "origin": origin,
        "provider": provider,
        "locality": locality,
        "redactions": redactions,
        "source": {"ref": b.source, "schemaRevisionId": src.revision},
        "target": {"ref": b.target, "schemaRevisionId": tgt.revision},
        "candidates": out_cands,
        "questions": questions,
        "rejected": rejected,
        "notes": notes,
        "draft": draft,
        "typeCheck": type_check,
        "weakensContract": !weakened.is_empty(),
        "weakenings": weakened,
        "reviewRequired": true,
        "stored": false,
    })))
}

// ------------------------------------------------------------------ repairs

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RepairReq {
    /// Only repairs for this obligation id (required with `useModel`).
    #[serde(default)]
    obligation: Option<String>,
    /// Also ask the AI worker for repair candidates (consent and budget apply).
    #[serde(default)]
    use_model: bool,
}

/// The shape of a validated witness: which top-level paths it has, their kinds, which differ
/// between the two inputs of a collision, which are absent, and the runtime error code.
/// Never the values themselves.
fn witness_shape(w: &contractlens_verify::Witness, src: &Ty) -> Value {
    let kind = |p: &str| match src {
        Ty::Record { fields, .. } => fields
            .iter()
            .find(|f| f.name == p)
            .map(|f| f.ty.kind_name())
            .unwrap_or("unknown"),
        _ => "unknown",
    };
    let keys: BTreeSet<String> = w
        .inputs
        .iter()
        .filter_map(Value::as_object)
        .flat_map(|o| o.keys().cloned())
        .collect();
    let missing =
        |v: Option<&Value>| v.is_none() || v.is_some_and(|x| x["$missing"] == json!(true));
    let absent: Vec<&String> = keys
        .iter()
        .filter(|k| {
            w.inputs.iter().any(|i| {
                let v = i.get(k.as_str());
                missing(v) || v == Some(&Value::Null)
            })
        })
        .collect();
    let differs: Vec<&String> = if w.inputs.len() == 2 {
        keys.iter()
            .filter(|k| w.inputs[0].get(k.as_str()) != w.inputs[1].get(k.as_str()))
            .collect()
    } else {
        vec![]
    };
    let error = &w.observed["error"];
    json!({
        "inputs": w.inputs.len(),
        "paths": keys,
        "kinds": keys.iter().map(|k| (k.clone(), json!(kind(k)))).collect::<serde_json::Map<_, _>>(),
        "absent": absent,
        "differs": differs,
        "error": if error.is_object() { json!({"code": error["code"], "at": error["at"]}) } else { Value::Null },
    })
}

const PATCH_KEYS: [&str; 8] = [
    "mapping",
    "inverse",
    "preserve",
    "domain",
    "targetDomain",
    "lossPolicy",
    "complement",
    "mode",
];

/// Merge a model patch into a spec: `mapping`, `inverse`, `domain` and `targetDomain` merge
/// per entry; the other keys replace. Returns the patched spec or why it is unusable.
fn apply_patch(spec: &MappingSpec, patch: &Value) -> Result<MappingSpec, String> {
    let Some(pobj) = patch.as_object() else {
        return Err("the patch is not an object".into());
    };
    if pobj.is_empty() {
        return Err("the patch is empty".into());
    }
    let mut v = serde_json::to_value(spec).map_err(|e| e.to_string())?;
    for (k, x) in pobj {
        if !PATCH_KEYS.contains(&k.as_str()) {
            return Err(format!("'{k}' cannot be changed by a repair"));
        }
        match k.as_str() {
            "mapping" | "inverse" | "domain" | "targetDomain" => {
                let Some(entries) = x.as_object() else {
                    return Err(format!("'{k}' must be an object"));
                };
                if !v[k].is_object() {
                    v[k] = json!({});
                }
                for (e, val) in entries {
                    v[k][e] = val.clone();
                }
            }
            _ => v[k] = x.clone(),
        }
    }
    serde_json::from_value(v).map_err(|e| {
        format!(
            "the patched mapping is not valid: {}",
            clip(&e.to_string(), 200)
        )
    })
}

/// Deterministic repairs for a verification job, enriched with the IR of its mapping
/// versions; with `useModel`, model repair candidates that are type-checked and re-verified
/// as a bounded dry run (never stored, never applied) (CL-FR-27, CL-T-26).
pub(crate) async fn job_repairs(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
    raw: Bytes,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    // Access first: the answer for a job the caller cannot see never depends on the body.
    let (job, proj) = scoped(&st, &p, "job", &id, Perm::Read).await?;
    let b: RepairReq = if raw.is_empty() {
        RepairReq {
            obligation: None,
            use_model: false,
        }
    } else {
        body(&raw)?
    };
    if b.use_model {
        require(&proj, &p, Perm::Write)?;
    }
    let pid = job["projectId"].as_str().unwrap_or("").to_string();
    if job["kind"] != "verification" || job["state"] != "succeeded" {
        return Err(Problem::conflict(
            "repairs are derived from a succeeded verification job",
        ));
    }
    let report: contractlens_verify::Report =
        serde_json::from_value(job["result"]["report"].clone()).map_err(Problem::internal)?;
    let mut versions = vec![];
    let mut stages = vec![];
    for vid in job["input"]["versionIds"]
        .as_array()
        .cloned()
        .unwrap_or_default()
    {
        let v = load(&st, "mapping_version", vid.as_str().unwrap_or("")).await?;
        if v["projectId"] != json!(pid) {
            return Err(Problem::not_found());
        }
        let ir: contractlens_core::ir::TransformIr =
            serde_json::from_value(v["ir"].clone()).map_err(Problem::internal)?;
        stages.push(ir);
        versions.push(v);
    }
    let mut repairs = contractlens_verify::repair::suggest_with(&report, &stages);
    if let Some(o) = &b.obligation {
        if report.result(o).is_none() {
            return Err(Problem::invalid(format!(
                "obligation '{o}' is not part of this job"
            )));
        }
        repairs.retain(|r| &r.obligation == o);
    }
    let mut res = json!({
        "jobId": id, "obligation": b.obligation, "repairs": repairs, "candidates": [], "questions": [],
        "rejected": [], "reviewRequired": true, "origin": "deterministic", "stored": false,
    });
    if !b.use_model {
        return Ok(Json(res));
    }
    let Some(oid) = b.obligation.clone() else {
        return Err(Problem::invalid(
            "model repair candidates need an obligation",
        ));
    };
    if stages.len() != 1 {
        return Err(Problem::invalid(
            "model repair candidates are available for a single mapping version; verify the hop on its own",
        ));
    }
    let ob = report.result(&oid).expect("checked above").clone();
    let gate = model_gate(&st, &p, &pid, &proj, "mapping.repair.model", &id).await?;
    let version = &versions[0];
    let ir = &stages[0];
    let (spec, _) = parse_mapping(
        version["text"].as_str().unwrap_or(""),
        &Limits::for_mappings(),
    )
    .map_err(|_| Problem::internal("stored mapping text does not parse"))?;
    let mut red = Redactor::default();
    let as_json = |t: &Ty| serde_json::to_value(t).expect("ty");
    let types = red
        .ty(&as_json(&ir.source), 0)
        .and_then(|s| red.ty(&as_json(&ir.target), 0).map(|t| (s, t)));
    let (rs, rt) = types.map_err(|e| {
        Problem::invalid(format!("schema context cannot be sent to the model: {e}"))
    })?;
    let catalog = suggest::evidence_catalog(&ir.source, &ir.target);
    let shape = ob
        .witness
        .as_ref()
        .filter(|w| w.validated)
        .map(|w| witness_shape(w, &ir.source));
    let req = json!({
        "obligation": red.strings(&json!({"id": ob.id, "kind": ob.kind, "status": ob.status, "reason": ob.reason.as_ref().map(|r| clip(r, 300))})),
        "source": {"ref": red.strings(&json!(spec.source.schema())), "type": rs},
        "target": {"ref": red.strings(&json!(spec.target.schema())), "type": rt},
        "mode": spec.mode,
        "mapping": red.strings(&json!(spec.mapping)),
        "witnessShape": red.strings(&json!(shape)),
        "repairs": red.strings(&json!(repairs.iter().map(|r| json!({"kind": r.kind, "summary": r.summary, "weakensContract": r.weakens_contract, "reviewerRole": r.reviewer_role})).collect::<Vec<_>>())),
        "evidence": red.strings(&json!(catalog)),
        "policy": {"allowExternal": gate.consent == Consent::External},
    });
    let bytes = req.to_string().len();
    record(&st, &pid, &p, "mapping.repair.model.attempt", &id, json!({"obligation": oid, "bytesSent": bytes, "consent": gate.consent.as_str(), "locality": gate.locality, "redactions": red.count})).await?;
    let v = match call_worker(&st, &gate.url, "/v1/repair", &req).await {
        Ok(v) => v,
        Err(outcome) => {
            record(
                &st,
                &pid,
                &p,
                "mapping.repair.model",
                &id,
                json!({"obligation": oid, "outcome": outcome, "bytesSent": bytes}),
            )
            .await?;
            return Err(gateway(outcome));
        }
    };
    let cat = evidence_set(&catalog);
    let pins: BTreeMap<String, String> = [
        (
            spec.source.schema().to_string(),
            version["sourceSchemaRevisionId"]
                .as_str()
                .unwrap_or("")
                .to_string(),
        ),
        (
            spec.target.schema().to_string(),
            version["targetSchemaRevisionId"]
                .as_str()
                .unwrap_or("")
                .to_string(),
        ),
    ]
    .into_iter()
    .collect();
    let mut fields: BTreeSet<String> = BTreeSet::new();
    for t in [&ir.source, &ir.target] {
        if let Ty::Record { fields: fs, .. } = t {
            fields.extend(fs.iter().map(|f| f.name.clone()));
        }
    }
    let mut cands = vec![];
    let mut rejected = vec![];
    for (i, mc) in v["candidates"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .enumerate()
        .take(20)
    {
        let reject =
            |code: &str, reason: String| json!({"index": i, "code": code, "reason": reason});
        let evidence = match cited(&mc["evidence"], &cat) {
            Ok(e) => e,
            Err(why) => {
                rejected.push(reject("EVIDENCE_NOT_OFFERED", why));
                continue;
            }
        };
        let next = match apply_patch(&spec, &mc["patch"]) {
            Ok(s) => s,
            Err(why) => {
                rejected.push(reject("UNUSABLE_PATCH", why));
                continue;
            }
        };
        // The server decides what weakens the contract; the model's own flag can only add.
        let found = weakenings(&spec, &next);
        let weakens = !found.is_empty() || mc["weakensContract"] == json!(true);
        let role = if weakens {
            "domain_reviewer"
        } else {
            mc["reviewerRole"]
                .as_str()
                .filter(|r| matches!(*r, "target_schema_owner" | "domain_reviewer"))
                .unwrap_or("none")
        };
        let text = serde_json::to_string_pretty(&next).expect("spec");
        let check = match check_text(&st, &pid, &text, &pins).await {
            Ok(c) => c,
            Err(e) => {
                rejected.push(json!({"index": i, "code": "TYPE_CHECK_FAILED", "reason": e.message, "diagnostics": e.fields}));
                continue;
            }
        };
        let type_check = json!({"ok": check["ok"], "diagnostics": check["diagnostics"]});
        let dry = if check["ok"] == json!(true) {
            match serde_json::from_value::<contractlens_core::ir::TransformIr>(check["ir"].clone())
            {
                Ok(pir) => dry_run(&st, pir, &oid).await,
                Err(_) => json!(null),
            }
        } else {
            json!(null)
        };
        cands.push(json!({
            "origin": "model",
            "summary": clip(mc["summary"].as_str().unwrap_or("model repair candidate"), 500),
            "patch": mc["patch"],
            "weakensContract": weakens,
            "weakenings": found,
            "reviewerRole": role,
            "evidence": evidence,
            "questions": model_questions(&mc["questions"], &fields),
            "typeCheck": type_check,
            "dryRun": dry,
            "requiresReview": true,
            "requiresRerun": true,
        }));
    }
    record(&st, &pid, &p, "mapping.repair.model", &id, json!({
        "obligation": oid, "outcome": "ok", "bytesSent": bytes, "candidates": cands.len(), "rejected": rejected.len(),
        "weakensContract": cands.iter().any(|c| c["weakensContract"] == json!(true)), "provider": v["provider"],
    })).await?;
    res["candidates"] = json!(cands);
    res["rejected"] = json!(rejected);
    res["questions"] = json!(model_questions(&v["questions"], &fields));
    res["origin"] = json!("model");
    res["provider"] = v["provider"].clone();
    res["locality"] = json!(gate.locality);
    Ok(Json(res))
}

/// Re-verify a patched mapping with a bounded profile. The result is informational: it is
/// not stored, it is no gate, and the change still needs review and a full verification.
async fn dry_run(st: &St, ir: contractlens_core::ir::TransformIr, oid: &str) -> Value {
    let solver = st.solver.clone();
    let oid = oid.to_string();
    let adapters = contractlens_engine::adapters::adapters_of(st.plugins.values());
    let r = tokio::task::spawn_blocking(move || {
        let _plugins = contractlens_engine::adapters::serve(adapters, None);
        let mut v = contractlens_verify::Verifier::new(solver.as_ref());
        v.profile.timeout_ms = v.profile.timeout_ms.min(5_000);
        v.profile.total_budget_ms = v.profile.total_budget_ms.min(30_000);
        v.samples = 200;
        let report = v.verify(&ir);
        let ob = report.result(&oid).map(|o| json!({"id": o.id, "status": o.status}));
        json!({"verdict": report.verdict, "summary": report.summary, "obligation": ob,
               "note": "bounded dry run: not stored and not a gate; approve the change, then verify again"})
    })
    .await;
    r.unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consent_reads_the_tri_state_and_the_legacy_boolean() {
        for (v, c) in [
            (json!(true), Consent::Local),
            (json!(false), Consent::Off),
            (json!("local"), Consent::Local),
            (json!("external"), Consent::External),
            (json!("off"), Consent::Off),
            (json!("EXTERNAL"), Consent::Off),
            (json!(null), Consent::Off),
        ] {
            assert_eq!(consent(&json!({"aiConsent": v})), c, "{v}");
        }
        assert_eq!(consent(&json!({})), Consent::Off);
    }

    #[test]
    fn redaction_matches_the_shared_canary_fixture() {
        let f: Value = serde_json::from_str(include_str!(
            "../../../services/ai-worker/tests/fixtures/privacy-canaries.json"
        ))
        .unwrap();
        let mut red = Redactor::default();
        let out = red.ty(&f["type"], 0).unwrap();
        assert_eq!(out, f["redacted"]);
        assert_eq!(json!(red.count), f["count"]);
        let text = out.to_string();
        for c in f["canaries"].as_array().unwrap() {
            assert!(!text.contains(c.as_str().unwrap()), "{c} leaked: {text}");
        }
        // Idempotent: a redacted type passes through a second redaction unchanged.
        let mut again = Redactor::default();
        assert_eq!(again.ty(&out, 0).unwrap(), out);
    }

    #[test]
    fn nested_annotations_and_type_kinds_are_masked() {
        const MAIL: &str = "jane.doe@example.com";
        let t = json!({"kind": "record", "fields": [
            {"name": "a", "type": {"kind": MAIL},
             "annotations": {"meaning": {"note": [MAIL], MAIL: 1}, "unit": ["kg", MAIL], "owner": MAIL}},
            {"name": "b", "type": {"kind": MAIL}, "annotations": {"pii": true}},
            {"name": "c", "type": {"kind": {"x": MAIL}}, "annotations": {"pii": true}},
        ]});
        let mut red = Redactor::default();
        let out = red.ty(&t, 0).unwrap();
        assert!(!out.to_string().contains("jane.doe"), "{out}");
        assert_eq!(out["fields"][0]["annotations"]["unit"][0], "kg");
        assert!(out["fields"][0]["annotations"].get("owner").is_none());
        assert_eq!(out["fields"][2]["type"]["kind"], "opaque");
        assert_eq!(red.count, 7, "{out}");
        let mut again = Redactor::default();
        assert_eq!(again.ty(&out, 0).unwrap(), out);
    }

    #[test]
    fn patches_only_touch_the_mapping_contract() {
        let (spec, _) = parse_mapping(
            "apiVersion: contractlens.io/v1\nsource: a#A\ntarget: b#B\nmode: preserve_selected\npreserve: [s]\nmapping:\n  t: {op: field, path: s}\n",
            &Limits::for_mappings(),
        )
        .unwrap();
        assert!(apply_patch(&spec, &json!({"apiVersion": "x"})).is_err());
        assert!(apply_patch(&spec, &json!({})).is_err());
        let next = apply_patch(
            &spec,
            &json!({"lossPolicy": {"allow": ["s"]}, "preserve": [], "mode": "explicit_loss"}),
        )
        .unwrap();
        let w = weakenings(&spec, &next);
        assert_eq!(w.len(), 3, "{w:?}");
        let fixed =
            apply_patch(&spec, &json!({"mapping": {"u": {"op": "lit", "value": 1}}})).unwrap();
        assert!(weakenings(&spec, &fixed).is_empty());
        assert_eq!(fixed.mapping.len(), 2);
        // A repair can neither touch the declared invariants nor drop a relation unnoticed.
        assert!(apply_patch(&spec, &json!({"invariants": []})).is_err());
        let related = apply_patch(&spec, &json!({"preserve": [{"path": "s", "to": "t"}]})).unwrap();
        assert!(weakenings(&spec, &related).is_empty());
        assert_eq!(weakenings(&related, &spec).len(), 1);
    }
}
