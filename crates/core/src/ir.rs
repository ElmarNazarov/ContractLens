//! Canonical transform IR (CL-FR-13). Deterministically serialized; its digest binds proofs,
//! artifacts and bundles. Every node carries the JSON pointer of the DSL node it came from.
use crate::decimal::Rounding;
use crate::dsl::Mode;
use crate::schema::Ty;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    Field {
        path: Vec<String>,
    },
    Complement {
        path: Vec<String>,
    },
    Item {
        depth: u32,
    },
    Get {
        path: Vec<String>,
    },
    Lit {
        value: serde_json::Value,
    },
    Record {
        names: Vec<String>,
    },
    Vector,
    MapEnum {
        cases: Vec<(String, String)>,
        default: Option<String>,
    },
    If,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
    Not,
    IsMissing,
    IsNull,
    IsPresent,
    /// args: [value, on_missing?, on_null?] in that order, presence given by flags.
    Coalesce {
        has_missing: bool,
        has_null: bool,
    },
    Add,
    Sub,
    Mul,
    Neg,
    ExactMinorUnits {
        scale: u32,
    },
    FromMinorUnits {
        scale: u32,
    },
    Rescale {
        scale: u32,
        rounding: Rounding,
    },
    ScaleRatio {
        numer: i64,
        denom: i64,
        scale: u32,
        rounding: Rounding,
    },
    CastExact {
        to: Ty,
    },
    Concat,
    ParseInt,
    ToString,
    /// `tz`: `None` for UTC, else a fixed offset `+hh:mm` / `-hh:mm`.
    TsDate {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tz: Option<String>,
    },
    Len,
    Index {
        index: u32,
    },
    Vmap,
    Split {
        sep: String,
        max_parts: u32,
    },
    /// args: [vector, predicate].
    Filter {
        loss: String,
    },
    /// args: [vector, init, body].
    Fold {
        loss: String,
    },
    /// Accumulator of the enclosing `fold` (index into the scope stack, like `item`).
    Acc {
        depth: u32,
    },
    /// args: [left vector, right vector]. Result items are records `{left, right}`.
    Join {
        left_key: Vec<String>,
        right_key: Vec<String>,
        max_matches: u32,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        keep_unmatched: bool,
        loss: String,
    },
    /// args: [vector, key to find].
    Lookup {
        key: Vec<String>,
    },
    /// args: [union value, one body per tag in `tags` order, default body if `has_default`].
    /// Every body sees one extra `item` scope (the value).
    MatchTag {
        discriminator: String,
        tags: Vec<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        has_default: bool,
    },
    /// args: one per field in `names` order.
    Tagged {
        discriminator: String,
        tag: String,
        names: Vec<String>,
    },
    /// args: [value]. The node type is the declared result type.
    Plugin {
        plugin: String,
        operation: String,
        digest: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct Node {
    #[serde(flatten)]
    pub op: Op,
    pub ty: Ty,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub may_missing: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub may_null: bool,
    pub at: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<Node>,
}

impl Node {
    pub fn walk<'a>(&'a self, f: &mut dyn FnMut(&'a Node)) {
        f(self);
        for a in &self.args {
            a.walk(f);
        }
    }
    pub fn source_paths(&self) -> Vec<Vec<String>> {
        let mut out = vec![];
        self.walk(&mut |n| {
            if let Op::Field { path } = &n.op
                && !out.contains(path)
            {
                out.push(path.clone());
            }
        });
        out
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct Output {
    pub name: String,
    pub node: Node,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
pub struct PreserveIr {
    pub path: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub equiv: Option<Vec<Vec<String>>>,
    /// Tolerance in (units, scale).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tolerance: Option<(i128, u32)>,
}

/// A declared semantic invariant or preserved relation R(x, f(x)) (CL-FR-10, spec §8.1).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct InvariantIr {
    /// Obligation id: `invariant:<name>` or `relation:<source path>`.
    pub id: String,
    /// JSON pointer of the DSL element it came from (`/invariants/0`, `/preserve/2`).
    pub at: String,
    /// Boolean expression over the record `{src: <source value>, out: <mapping output>}`.
    /// The invariant holds for an input when it evaluates, without error, to `true`.
    pub node: Node,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rationale: Option<String>,
}

impl InvariantIr {
    /// Name of the operand records the expression reads: `src.<path>` and `out.<path>`.
    pub const SRC: &'static str = "src";
    pub const OUT: &'static str = "out";

    /// Evaluate the invariant for a source value and the mapping's output for it: `Ok(true)`
    /// when it holds, `Ok(false)` when it evaluates to false, missing or null, and the runtime
    /// error when it cannot be evaluated (which the verifier counts as a violation).
    pub fn holds(
        &self,
        src: &crate::value::Value,
        out: &crate::value::Value,
    ) -> Result<bool, RtError> {
        use crate::value::Value;
        let env = Value::Rec(
            [
                (Self::SRC.to_string(), src.clone()),
                (Self::OUT.to_string(), out.clone()),
            ]
            .into_iter()
            .collect(),
        );
        let o = Output {
            name: "holds".into(),
            node: self.node.clone(),
        };
        let r = crate::interp::run_outputs(std::slice::from_ref(&o), &env, None)?;
        Ok(matches!(
            r.at_path(&["holds".to_string()]),
            Value::Bool(true)
        ))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ComplementIr {
    pub fields: Vec<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttl_seconds: Option<u64>,
    /// Record type of the complement snapshot (projection of the source).
    pub ty: Ty,
    /// Retained paths classified as PII (nested paths included), retained only with the
    /// explicit `allowSensitive` approval.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sensitive: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "json-schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct TransformIr {
    pub kind: String,
    pub semantics: String,
    pub mode: Mode,
    pub spec_digest: String,
    pub source_schema_digest: String,
    pub target_schema_digest: String,
    /// Legal source domain D (schema type narrowed by approved domain rules).
    pub source: Ty,
    /// Target validity E.
    pub target: Ty,
    pub outputs: Vec<Output>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inverse: Option<Vec<Output>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inverse_origin: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inverse_unavailable: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub complement: Option<ComplementIr>,
    pub preserve: Vec<PreserveIr>,
    #[serde(default)]
    pub assumptions: Vec<String>,
    /// Declared invariants and preserved relations R(x, f(x)), each a verifier obligation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub invariants: Vec<InvariantIr>,
}

impl TransformIr {
    pub fn digest(&self) -> String {
        crate::digest::digest_json(self)
    }
    pub fn to_canonical_json(&self) -> String {
        crate::value::canonical_json(&serde_json::to_value(self).expect("ir"))
    }

    /// Deserialize an IR received from outside the compiler (bundle, database, runtime blob)
    /// and [`validate`](Self::validate) it. Use this instead of plain `serde_json` on every
    /// load path: the interpreter assumes the shape the type checker produces.
    pub fn from_json_validated(text: &str) -> Result<TransformIr, RtError> {
        let ir: TransformIr = serde_json::from_str(text)
            .map_err(|e| RtError::new("E_IR_INVALID", "", format!("malformed IR: {e}")))?;
        ir.validate()?;
        Ok(ir)
    }

    /// Structural validation of an IR (CL-FR-13): IR version, operator arity, literal and
    /// result types, decimal scales, positive ratio denominators, `item`/`acc` scopes, unique
    /// output names, depth and size bounds. A compiler-produced IR always passes; an IR that
    /// fails is rejected with `E_IR_INVALID` instead of panicking or silently mis-evaluating.
    pub fn validate(&self) -> Result<(), RtError> {
        if self.kind != crate::IR_VERSION {
            return Err(invalid(
                "/kind",
                format!("IR kind '{}' is not '{}'", self.kind, crate::IR_VERSION),
            ));
        }
        let mut budget = MAX_IR_NODES;
        check_outputs(&self.outputs, "/outputs", &mut budget)?;
        if let Some(inv) = &self.inverse {
            check_outputs(inv, "/inverse", &mut budget)?;
        }
        if let Some(c) = &self.complement
            && !matches!(c.ty, Ty::Record { .. })
        {
            return Err(invalid(
                "/complement/ty",
                "complement type must be a record",
            ));
        }
        for (k, p) in self.preserve.iter().enumerate() {
            if p.path.is_empty() {
                return Err(invalid(&format!("/preserve/{k}"), "empty preserved path"));
            }
        }
        let mut ids = std::collections::BTreeSet::new();
        for (k, inv) in self.invariants.iter().enumerate() {
            let at = format!("/invariants/{k}");
            if !ids.insert(inv.id.as_str()) {
                return Err(invalid(&at, format!("duplicate invariant '{}'", inv.id)));
            }
            if inv.node.ty != Ty::Bool {
                return Err(invalid(&at, "an invariant must be a boolean expression"));
            }
            let o = Output {
                name: inv.id.clone(),
                node: inv.node.clone(),
            };
            check_outputs(std::slice::from_ref(&o), &at, &mut budget)?;
        }
        Ok(())
    }
}

/// Upper bounds for [`TransformIr::validate`]: above what the mapping limits allow the
/// compiler to produce (expression depth at most twice the document depth of 64), low enough
/// to keep validation and evaluation of a hostile IR within a small thread stack.
pub const MAX_IR_DEPTH: usize = 256;
pub const MAX_IR_NODES: usize = 1_000_000;

use crate::interp::RtError;

fn invalid(at: &str, m: impl Into<String>) -> RtError {
    RtError::new("E_IR_INVALID", at, m)
}

fn check_outputs(outs: &[Output], base: &str, budget: &mut usize) -> Result<(), RtError> {
    let mut seen = std::collections::BTreeSet::new();
    for (i, o) in outs.iter().enumerate() {
        if !seen.insert(o.name.as_str()) {
            return Err(invalid(
                &format!("{base}/{i}"),
                format!("duplicate output '{}'", o.name),
            ));
        }
        // Iterative walk: a hostile IR must not overflow the validator's stack.
        let mut work: Vec<(&Node, Vec<bool>, usize)> = vec![(&o.node, vec![], 0)];
        while let Some((n, scopes, depth)) = work.pop() {
            let body = check_node(n, &scopes, depth, budget)?;
            for (i, a) in n.args.iter().enumerate().rev() {
                let s = match &body {
                    Some((b, s)) if i >= *b => s.clone(),
                    _ => scopes.clone(),
                };
                work.push((a, s, depth + 1));
            }
        }
    }
    Ok(())
}

fn scale_ok(s: u32, at: &str) -> Result<(), RtError> {
    if s > crate::decimal::MAX_SCALE {
        return Err(invalid(at, format!("scale {s} exceeds 18")));
    }
    Ok(())
}

fn ty_scale_ok(t: &Ty, at: &str) -> Result<(), RtError> {
    match t {
        Ty::Decimal { scale, .. } => scale_ok(*scale, at),
        Ty::Vector { item, .. } => ty_scale_ok(item, at),
        Ty::Nullable { of } => ty_scale_ok(of, at),
        Ty::TaggedUnion { cases, .. } => {
            for c in cases {
                ty_scale_ok(&c.ty, at)?;
            }
            Ok(())
        }
        Ty::Record { fields, .. } => {
            for f in fields {
                ty_scale_ok(&f.ty, at)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Check one node. `scopes` mirrors the interpreter's `Env::items` stack (`true` marks a fold
/// accumulator). Returns the index of the first operand that is an iteration body (every later
/// operand is one too) and the scopes the bodies see.
fn check_node(
    n: &Node,
    scopes: &[bool],
    depth: usize,
    budget: &mut usize,
) -> Result<Option<(usize, Vec<bool>)>, RtError> {
    let at = n.at.as_str();
    if depth > MAX_IR_DEPTH {
        return Err(invalid(at, "IR nesting too deep"));
    }
    if *budget == 0 {
        return Err(invalid(at, "IR has too many nodes"));
    }
    *budget -= 1;
    ty_scale_ok(&n.ty, at)?;
    let argc = n.args.len();
    let want = |k: usize| -> Result<(), RtError> {
        if argc != k {
            return Err(invalid(
                at,
                format!("operator takes {k} operand(s), got {argc}"),
            ));
        }
        Ok(())
    };
    let is_bool = matches!(n.ty, Ty::Bool);
    let ty_is = |ok: bool, what: &str| -> Result<(), RtError> {
        if !ok {
            return Err(invalid(
                at,
                format!("result type {} is not {what}", n.ty.kind_name()),
            ));
        }
        Ok(())
    };
    // Children are evaluated with extra scopes for iteration bodies only.
    let mut body_scopes: Option<(usize, Vec<bool>)> = None;
    match &n.op {
        Op::Field { path } | Op::Complement { path } => {
            want(0)?;
            if path.is_empty() {
                return Err(invalid(at, "empty path"));
            }
        }
        Op::Item { depth: d } | Op::Acc { depth: d } => {
            want(0)?;
            let acc = matches!(n.op, Op::Acc { .. });
            match scopes.get(*d as usize) {
                Some(a) if *a == acc => {}
                _ => return Err(invalid(at, "item/acc refers to no enclosing scope")),
            }
        }
        Op::Get { .. } => want(1)?,
        Op::Lit { value } => {
            want(0)?;
            use serde_json::Value as J;
            let ok = match value {
                J::Null => matches!(n.ty, Ty::Null),
                J::Bool(_) => is_bool,
                J::Number(_) => {
                    n.ty.is_numeric() && crate::interp::lit_value_checked(value, &n.ty, at).is_ok()
                }
                J::String(_) => n.ty.is_stringy(),
                _ => false,
            };
            if !ok {
                return Err(invalid(
                    at,
                    format!("literal {value} does not fit its type {}", n.ty.kind_name()),
                ));
            }
        }
        Op::Record { names } => {
            want(names.len())?;
            let uniq: std::collections::BTreeSet<&String> = names.iter().collect();
            if uniq.len() != names.len() {
                return Err(invalid(at, "duplicate record field"));
            }
        }
        Op::MapEnum { .. } | Op::IsMissing | Op::IsNull | Op::IsPresent => {
            want(1)?;
            if !matches!(n.op, Op::MapEnum { .. }) {
                ty_is(is_bool, "bool")?;
            }
        }
        Op::If => want(3)?,
        Op::Eq | Op::Ne | Op::Lt | Op::Le | Op::Gt | Op::Ge => {
            want(2)?;
            ty_is(is_bool, "bool")?;
        }
        Op::And | Op::Or => ty_is(is_bool, "bool")?,
        Op::Not => {
            want(1)?;
            ty_is(is_bool, "bool")?;
        }
        Op::Coalesce {
            has_missing,
            has_null,
        } => want(1 + *has_missing as usize + *has_null as usize)?,
        Op::Add | Op::Sub | Op::Mul => {
            want(2)?;
            ty_is(n.ty.is_numeric(), "numeric")?;
        }
        Op::Neg => {
            want(1)?;
            ty_is(n.ty.is_numeric(), "numeric")?;
        }
        Op::ExactMinorUnits { scale } => {
            want(1)?;
            scale_ok(*scale, at)?;
            ty_is(matches!(n.ty, Ty::Int { .. }), "int")?;
        }
        Op::FromMinorUnits { scale } | Op::Rescale { scale, .. } => {
            want(1)?;
            scale_ok(*scale, at)?;
            ty_is(
                matches!(n.ty, Ty::Decimal { scale: s, .. } if s == *scale),
                "a decimal at the operator's scale",
            )?;
        }
        Op::ScaleRatio { denom, scale, .. } => {
            want(1)?;
            scale_ok(*scale, at)?;
            if *denom <= 0 {
                return Err(invalid(at, "ratio denominator must be positive"));
            }
            ty_is(
                matches!(n.ty, Ty::Decimal { scale: s, .. } if s == *scale),
                "a decimal at the operator's scale",
            )?;
        }
        Op::CastExact { to } => {
            want(1)?;
            ty_is(&n.ty == to, "the cast target")?;
        }
        Op::ParseInt | Op::Len => {
            want(1)?;
            ty_is(matches!(n.ty, Ty::Int { .. }), "int")?;
        }
        Op::ToString | Op::Index { .. } => want(1)?,
        Op::TsDate { tz } => {
            want(1)?;
            if let Some(z) = tz
                && crate::interp::parse_fixed_offset(z).is_none()
            {
                return Err(invalid(
                    at,
                    format!("ts_date offset '{z}' is not +hh:mm/-hh:mm"),
                ));
            }
        }
        Op::Join {
            left_key,
            right_key,
            max_matches,
            ..
        } => {
            want(2)?;
            if left_key.is_empty() || right_key.is_empty() {
                return Err(invalid(at, "join keys must be non-empty paths"));
            }
            if *max_matches == 0 || *max_matches > crate::typecheck::MAX_JOIN_MATCHES {
                return Err(invalid(at, "join max_matches must be in 1..=1024"));
            }
            ty_is(matches!(n.ty, Ty::Vector { .. }), "vector")?;
        }
        Op::Lookup { key } => {
            want(2)?;
            if key.is_empty() {
                return Err(invalid(at, "lookup key must be a non-empty path"));
            }
        }
        Op::MatchTag {
            tags, has_default, ..
        } => {
            want(1 + tags.len() + *has_default as usize)?;
            let uniq: std::collections::BTreeSet<&String> = tags.iter().collect();
            if uniq.len() != tags.len() || (tags.is_empty() && !*has_default) {
                return Err(invalid(at, "match_tag needs distinct tags or a default"));
            }
            let mut s = scopes.to_vec();
            s.push(false);
            body_scopes = Some((1, s));
        }
        Op::Tagged {
            discriminator,
            names,
            ..
        } => {
            want(names.len())?;
            let uniq: std::collections::BTreeSet<&String> = names.iter().collect();
            if uniq.len() != names.len() || uniq.contains(discriminator) {
                return Err(invalid(
                    at,
                    "duplicate tagged field or redeclared discriminator",
                ));
            }
            ty_is(matches!(n.ty, Ty::TaggedUnion { .. }), "a tagged union")?;
        }
        Op::Plugin {
            plugin,
            operation,
            digest,
        } => {
            want(1)?;
            use crate::plugin_op::{boundary_type, is_digest, is_name};
            if !is_name(plugin) || !is_name(operation) || !is_digest(digest) {
                return Err(invalid(at, "plugin operation is not named and pinned"));
            }
            boundary_type(&n.ty).map_err(|m| invalid(at, m))?;
        }
        Op::Split { sep, max_parts } => {
            want(1)?;
            if sep.is_empty() || *max_parts == 0 || *max_parts > crate::typecheck::MAX_SPLIT_PARTS {
                return Err(invalid(at, "split needs a separator and 1..=1024 parts"));
            }
        }
        Op::Vmap | Op::Filter { .. } => {
            want(2)?;
            let mut s = scopes.to_vec();
            s.push(false);
            body_scopes = Some((1, s));
        }
        Op::Fold { .. } => {
            want(3)?;
            let mut s = scopes.to_vec();
            s.push(false);
            s.push(true);
            body_scopes = Some((2, s));
        }
        // Variadic operators (vector, concat) take any number of operands.
        _ => {}
    }
    Ok(body_scopes)
}
