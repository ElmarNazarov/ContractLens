//! Mapping DSL: declarative, typed, pure. Canonical form is the JSON AST below; YAML is a
//! restricted front-end for the same AST (CL-FR-11). There is no eval, shell, network,
//! clock, randomness, recursion or unbounded loop construct in the grammar: `vmap`,
//! `filter` and `fold` iterate once over a finite input vector, `split` uses a literal
//! separator and a declared part bound.
use crate::decimal::Rounding;
use crate::diag::Diagnostic;
use crate::schema::Ty;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const API_VERSION: &str = "contractlens.io/v1";

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// One-way mapping that must preserve the selected projection.
    PreserveSelected,
    /// Reversible transformation within the declared domain.
    Bijective,
    /// Stateful lens with an approved retained complement.
    Lens,
    /// Lossy mapping with an approved loss contract.
    ExplicitLoss,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum SchemaRef {
    Name(String),
    Full {
        schema: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        entity: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        format: Option<String>,
    },
}

impl SchemaRef {
    pub fn schema(&self) -> &str {
        match self {
            SchemaRef::Name(s) => s.split('#').next().unwrap_or(s),
            SchemaRef::Full { schema, .. } => schema,
        }
    }
    pub fn entity(&self) -> Option<&str> {
        match self {
            SchemaRef::Name(s) => s.split_once('#').map(|x| x.1),
            SchemaRef::Full { entity, .. } => entity.as_deref(),
        }
    }
    pub fn format(&self) -> Option<&str> {
        match self {
            SchemaRef::Full { format, .. } => format.as_deref(),
            _ => None,
        }
    }
}

/// Restriction of the legal domain for one path. Enforced by the runtime guard *and* the
/// proof, so a proof never covers a domain broader than the adapter accepts.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DomainRule {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<String>,
    /// Maximum number of significant fraction digits for decimals.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_fraction_digits: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub values: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_items: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_items: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_len: Option<u32>,
    #[serde(default)]
    pub not_null: bool,
    #[serde(default)]
    pub required: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum PreserveItem {
    Path(String),
    Spec(PreserveSpec),
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreserveSpec {
    pub path: String,
    /// Approved quotient: values in the same class are considered equivalent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub equiv: Option<Vec<Vec<String>>>,
    /// Approved absolute numeric tolerance (exact decimal text).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tolerance: Option<String>,
}

impl PreserveItem {
    pub fn spec(&self) -> PreserveSpec {
        match self {
            PreserveItem::Path(p) => PreserveSpec {
                path: p.clone(),
                equiv: None,
                tolerance: None,
            },
            PreserveItem::Spec(s) => s.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ComplementMode {
    #[default]
    Disabled,
    Enabled,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LossPolicy {
    /// Source paths whose information may be lost (approved).
    #[serde(default)]
    pub allow: Vec<String>,
    /// Source paths whose loss is explicitly prohibited (always verified).
    #[serde(default)]
    pub prohibited: Vec<String>,
    #[serde(default)]
    pub complement: ComplementMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewer: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ComplementSpec {
    /// Source paths retained in the complement.
    pub fields: Vec<String>,
    /// Source path that identifies the entity the complement is bound to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// Retaining fields annotated `pii` requires this explicit approval flag.
    #[serde(default)]
    pub allow_sensitive: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttl_seconds: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MappingSpec {
    pub api_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub source: SchemaRef,
    pub target: SchemaRef,
    pub mode: Mode,
    #[serde(default)]
    pub domain: BTreeMap<String, DomainRule>,
    #[serde(default)]
    pub target_domain: BTreeMap<String, DomainRule>,
    #[serde(default)]
    pub preserve: Vec<PreserveItem>,
    pub mapping: BTreeMap<String, Expr>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inverse: Option<BTreeMap<String, Expr>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub complement: Option<ComplementSpec>,
    #[serde(default)]
    pub loss_policy: LossPolicy,
}

type B = Box<Expr>;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Expr {
    /// Read a source path (dotted). Absent -> Missing, null step -> Null.
    Field {
        path: String,
    },
    /// Read a retained complement path (lens mode inverse only).
    Complement {
        path: String,
    },
    /// Current element inside `vmap`.
    Item,
    Get {
        value: B,
        path: String,
    },
    Lit {
        value: serde_json::Value,
        #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
        ty: Option<String>,
    },
    Record {
        fields: BTreeMap<String, Expr>,
    },
    Vector {
        items: Vec<Expr>,
    },
    MapEnum {
        value: B,
        cases: BTreeMap<String, String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<String>,
    },
    If {
        cond: B,
        then: B,
        #[serde(rename = "else", alias = "otherwise")]
        otherwise: B,
    },
    Eq {
        a: B,
        b: B,
    },
    Ne {
        a: B,
        b: B,
    },
    Lt {
        a: B,
        b: B,
    },
    Le {
        a: B,
        b: B,
    },
    Gt {
        a: B,
        b: B,
    },
    Ge {
        a: B,
        b: B,
    },
    And {
        args: Vec<Expr>,
    },
    Or {
        args: Vec<Expr>,
    },
    Not {
        value: B,
    },
    IsMissing {
        value: B,
    },
    IsNull {
        value: B,
    },
    IsPresent {
        value: B,
    },
    Coalesce {
        value: B,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        on_missing: Option<B>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        on_null: Option<B>,
    },
    Add {
        a: B,
        b: B,
    },
    Sub {
        a: B,
        b: B,
    },
    Mul {
        a: B,
        b: B,
    },
    Neg {
        value: B,
    },
    /// Decimal -> integer minor units at `scale`; error `E_INEXACT` if precision would be lost.
    ExactMinorUnits {
        value: B,
        scale: u32,
    },
    /// Integer minor units -> decimal at `scale`.
    FromMinorUnits {
        value: B,
        scale: u32,
    },
    Rescale {
        value: B,
        scale: u32,
        rounding: Rounding,
    },
    /// value * numer / denom at `scale` with explicit rounding (exact unit conversion).
    ScaleRatio {
        value: B,
        numer: i64,
        denom: i64,
        scale: u32,
        rounding: Rounding,
    },
    CastExact {
        value: B,
        to: Ty,
    },
    Concat {
        parts: Vec<Expr>,
    },
    ParseInt {
        value: B,
    },
    ToString {
        value: B,
    },
    /// RFC 3339 timestamp -> UTC calendar date. Runtime-only (not in the proof fragment).
    TsDate {
        value: B,
    },
    Len {
        value: B,
    },
    Index {
        value: B,
        index: u32,
    },
    Vmap {
        value: B,
        body: B,
    },
    /// Split a string on a literal, non-empty separator into at most `max_parts` parts
    /// (certified bounded pattern: no regex). More parts -> `E_SPLIT`.
    Split {
        value: B,
        sep: String,
        max_parts: u32,
    },
    /// Keep the vector items for which `pred` (evaluated with `item`) is true. Bounded by the
    /// input length. Dropping items loses information: `loss` declares it (reported as an
    /// approved assumption).
    Filter {
        value: B,
        pred: B,
        loss: String,
    },
    /// Left fold over a vector: `acc` starts as `init`, then `body` (with `item` and `acc`)
    /// is evaluated once per item in list order. Aggregation loses information: `loss`
    /// declares it.
    Fold {
        value: B,
        init: B,
        body: B,
        loss: String,
    },
    /// Current accumulator inside a `fold` body.
    Acc,
}

impl Expr {
    pub fn op_name(&self) -> String {
        serde_json::to_value(self)
            .ok()
            .and_then(|v| v.get("op").and_then(|o| o.as_str().map(String::from)))
            .unwrap_or_default()
    }
    /// Child expressions with their JSON-pointer suffixes.
    pub fn children(&self) -> Vec<(String, &Expr)> {
        use Expr::*;
        fn one<'x>(k: &str, e: &'x B) -> Vec<(String, &'x Expr)> {
            vec![(format!("/{k}"), e.as_ref())]
        }
        match self {
            Field { .. } | Complement { .. } | Item | Acc | Lit { .. } => vec![],
            Get { value, .. }
            | Not { value }
            | IsMissing { value }
            | IsNull { value }
            | IsPresent { value }
            | Neg { value }
            | ExactMinorUnits { value, .. }
            | FromMinorUnits { value, .. }
            | Rescale { value, .. }
            | ScaleRatio { value, .. }
            | CastExact { value, .. }
            | ParseInt { value }
            | ToString { value }
            | TsDate { value }
            | Len { value }
            | Index { value, .. }
            | Split { value, .. }
            | MapEnum { value, .. } => one("value", value),
            Record { fields } => fields
                .iter()
                .map(|(k, v)| (format!("/fields/{k}"), v))
                .collect(),
            Vector { items } => items
                .iter()
                .enumerate()
                .map(|(i, v)| (format!("/items/{i}"), v))
                .collect(),
            And { args } | Or { args } => args
                .iter()
                .enumerate()
                .map(|(i, v)| (format!("/args/{i}"), v))
                .collect(),
            Concat { parts } => parts
                .iter()
                .enumerate()
                .map(|(i, v)| (format!("/parts/{i}"), v))
                .collect(),
            If {
                cond,
                then,
                otherwise,
            } => vec![
                ("/cond".into(), cond.as_ref()),
                ("/then".into(), then.as_ref()),
                ("/else".into(), otherwise.as_ref()),
            ],
            Eq { a, b }
            | Ne { a, b }
            | Lt { a, b }
            | Le { a, b }
            | Gt { a, b }
            | Ge { a, b }
            | Add { a, b }
            | Sub { a, b }
            | Mul { a, b } => vec![("/a".into(), a.as_ref()), ("/b".into(), b.as_ref())],
            Coalesce {
                value,
                on_missing,
                on_null,
            } => {
                let mut v = vec![("/value".to_string(), value.as_ref())];
                if let Some(e) = on_missing {
                    v.push(("/on_missing".into(), e.as_ref()));
                }
                if let Some(e) = on_null {
                    v.push(("/on_null".into(), e.as_ref()));
                }
                v
            }
            Vmap { value, body } => vec![
                ("/value".into(), value.as_ref()),
                ("/body".into(), body.as_ref()),
            ],
            Filter { value, pred, .. } => vec![
                ("/value".into(), value.as_ref()),
                ("/pred".into(), pred.as_ref()),
            ],
            Fold {
                value, init, body, ..
            } => vec![
                ("/value".into(), value.as_ref()),
                ("/init".into(), init.as_ref()),
                ("/body".into(), body.as_ref()),
            ],
        }
    }
    pub fn count_nodes(&self) -> usize {
        1 + self
            .children()
            .iter()
            .map(|(_, c)| c.count_nodes())
            .sum::<usize>()
    }
    pub fn depth(&self) -> usize {
        1 + self
            .children()
            .iter()
            .map(|(_, c)| c.depth())
            .max()
            .unwrap_or(0)
    }
    pub fn field(p: &str) -> Expr {
        Expr::Field { path: p.into() }
    }
}

impl MappingSpec {
    pub fn digest(&self) -> String {
        crate::digest::digest_json(self)
    }
    /// Render the canonical JSON AST.
    pub fn to_canonical_json(&self) -> String {
        crate::value::canonical_json(&serde_json::to_value(self).expect("spec"))
    }
}

/// Parse a mapping spec from YAML or JSON text with limits; diagnostics carry spans.
#[cfg(feature = "yaml")]
pub fn parse_mapping(
    text: &str,
    limits: &crate::limits::Limits,
) -> Result<(MappingSpec, crate::srcmap::Parsed), Vec<Diagnostic>> {
    let parsed = crate::srcmap::parse(text, limits).map_err(|d| vec![d])?;
    let spec = from_json_value(&parsed.value, limits).map_err(|mut ds| {
        for d in ds.iter_mut() {
            if d.span.is_none() {
                d.span = parsed.span_of(&d.path);
            }
        }
        ds
    })?;
    Ok((spec, parsed))
}

/// Decode the canonical JSON AST.
pub fn from_json_value(
    v: &serde_json::Value,
    limits: &crate::limits::Limits,
) -> Result<MappingSpec, Vec<Diagnostic>> {
    let spec: MappingSpec = serde_path_to_error::deserialize(v).map_err(|e| {
        let ptr = path_to_pointer(&e.path().to_string());
        let inner = e.into_inner().to_string();
        let code = if inner.contains("unknown variant") {
            "DSL_UNKNOWN_OP"
        } else if inner.contains("unknown field") {
            "DSL_UNKNOWN_FIELD"
        } else {
            "DSL_SHAPE"
        };
        vec![Diagnostic::error(code, ptr, inner)]
    })?;
    let mut diags = vec![];
    if spec.api_version != API_VERSION {
        diags.push(Diagnostic::error(
            "DSL_API_VERSION",
            "/apiVersion",
            format!(
                "unsupported apiVersion '{}', expected '{API_VERSION}'",
                spec.api_version
            ),
        ));
    }
    let mut total = 0;
    let mut check = |pfx: String, e: &Expr| {
        total += e.count_nodes();
        if e.depth() > limits.max_depth * 2 {
            diags.push(Diagnostic::error(
                "LIMIT_EXPR_DEPTH",
                pfx.clone(),
                "expression nesting too deep",
            ));
        }
    };
    for (k, e) in &spec.mapping {
        check(format!("/mapping/{k}"), e);
    }
    if let Some(inv) = &spec.inverse {
        for (k, e) in inv {
            check(format!("/inverse/{k}"), e);
        }
    }
    if total > limits.max_expr_nodes {
        diags.push(Diagnostic::error(
            "LIMIT_EXPR_NODES",
            "/mapping",
            format!(
                "mapping has {total} expression nodes; limit {}",
                limits.max_expr_nodes
            ),
        ));
    }
    if crate::diag::has_errors(&diags) {
        return Err(diags);
    }
    Ok(spec)
}

/// Convert serde_path_to_error's `a.b[0].c` into a JSON pointer `/a/b/0/c`.
fn path_to_pointer(p: &str) -> String {
    if p == "." || p.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    for seg in p.split('.') {
        let mut s = seg;
        while let Some(i) = s.find('[') {
            if i > 0 {
                out.push('/');
                out.push_str(&s[..i]);
            }
            // A map key may itself contain an unclosed `[`: take the rest of the segment.
            let j = s[i..].find(']').map(|j| i + j).unwrap_or(s.len());
            out.push('/');
            out.push_str(&s[i + 1..j]);
            s = &s[(j + 1).min(s.len())..];
        }
        if !s.is_empty() {
            out.push('/');
            out.push_str(s);
        }
    }
    out
}

#[cfg(all(test, feature = "yaml"))]
mod tests {
    use super::*;
    use crate::limits::Limits;
    const EX: &str = r#"
apiVersion: contractlens.io/v1
source: {schema: erp.json, entity: Order}
target: {schema: acc.json, entity: Order}
mode: preserve_selected
preserve: [order_id, {path: status, equiv: [[pending, reserved]]}]
mapping:
  order_id: {op: field, path: order_id}
  status:
    op: map_enum
    value: {op: field, path: status}
    cases: {pending: active, reserved: active}
  flag:
    op: if
    cond: {op: is_missing, value: {op: field, path: x}}
    then: {op: lit, value: true}
    otherwise: {op: lit, value: false}
"#;
    #[test]
    fn parses_example() {
        let (s, _) = parse_mapping(EX, &Limits::for_mappings()).unwrap();
        assert_eq!(s.mode, Mode::PreserveSelected);
        assert!(matches!(s.mapping["status"], Expr::MapEnum { .. }));
        assert_eq!(s.preserve[1].spec().equiv.unwrap()[0].len(), 2);
    }
    #[test]
    fn rejects_shell_op_with_span() {
        let bad = EX.replace("op: field, path: order_id", "op: shell, cmd: 'rm -rf /'");
        let e = parse_mapping(&bad, &Limits::for_mappings()).unwrap_err();
        assert_eq!(e[0].code, "DSL_UNKNOWN_OP");
        assert!(e[0].path.starts_with("/mapping/order_id"), "{}", e[0].path);
        assert_eq!(e[0].span.as_ref().unwrap().line, 8);
    }
    #[test]
    fn rejects_unknown_attribute() {
        let bad = EX.replace(
            "op: field, path: order_id",
            "op: field, path: order_id, eval: x",
        );
        assert_eq!(
            parse_mapping(&bad, &Limits::for_mappings()).unwrap_err()[0].code,
            "DSL_UNKNOWN_FIELD"
        );
    }
    #[test]
    fn enforces_node_limit() {
        let l = Limits {
            max_expr_nodes: 3,
            ..Limits::for_mappings()
        };
        assert_eq!(
            parse_mapping(EX, &l).unwrap_err()[0].code,
            "LIMIT_EXPR_NODES"
        );
    }
}
