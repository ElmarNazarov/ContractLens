//! Canonical transform IR (CL-FR-13). Deterministically serialized; its digest binds proofs,
//! artifacts and bundles. Every node carries the JSON pointer of the DSL node it came from.
use crate::decimal::Rounding;
use crate::dsl::Mode;
use crate::schema::Ty;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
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
    TsDate,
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
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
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
pub struct Output {
    pub name: String,
    pub node: Node,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PreserveIr {
    pub path: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub equiv: Option<Vec<Vec<String>>>,
    /// Tolerance in (units, scale).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tolerance: Option<(i128, u32)>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ComplementIr {
    pub fields: Vec<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttl_seconds: Option<u64>,
    /// Record type of the complement snapshot (projection of the source).
    pub ty: Ty,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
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
}

impl TransformIr {
    pub fn digest(&self) -> String {
        crate::digest::digest_json(self)
    }
    pub fn to_canonical_json(&self) -> String {
        crate::value::canonical_json(&serde_json::to_value(self).expect("ir"))
    }
}
