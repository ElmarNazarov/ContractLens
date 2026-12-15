//! Hard resource limits (CL-NFR-02). Callers may raise them only through an approved profile.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Limits {
    /// Maximum input document size in bytes (schema or mapping text).
    pub max_bytes: usize,
    /// Maximum number of nodes (objects, arrays, scalars) in a parsed document.
    pub max_nodes: usize,
    /// Maximum nesting depth of a parsed document or `$ref` chain.
    pub max_depth: usize,
    /// Maximum number of expression nodes in one mapping (typed mapping AST, CL-NFR-02).
    pub max_expr_nodes: usize,
    /// Maximum number of type nodes of a resolved source or target entity (typed shape,
    /// CL-NFR-02). Raw documents have their own, larger `max_nodes` budget because they carry
    /// descriptions and examples that never become types.
    pub max_type_nodes: usize,
    /// Maximum JSON payload size accepted by the runtime.
    pub max_payload_bytes: usize,
}

/// CL-NFR-02 default budget for typed nodes (mapping AST and resolved types).
pub const DEFAULT_TYPED_NODES: usize = 1000;

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_bytes: 10 * 1024 * 1024,
            max_nodes: 1000,
            max_depth: 32,
            max_expr_nodes: DEFAULT_TYPED_NODES,
            max_type_nodes: DEFAULT_TYPED_NODES,
            max_payload_bytes: 4 * 1024 * 1024,
        }
    }
}

impl Limits {
    /// Limits used for schema documents. Node budget is larger than the 1000-node
    /// "typed shape" default because raw documents carry descriptions/examples.
    pub fn for_schema_documents() -> Self {
        Limits {
            max_nodes: 200_000,
            ..Default::default()
        }
    }
    pub fn for_mappings() -> Self {
        Limits {
            max_nodes: 100_000,
            max_depth: 64,
            ..Default::default()
        }
    }

    /// Mapping limits with an approved override of the typed-node budgets (CL-NFR-02: "larger
    /// caps approved"). The override can only raise the budgets; the compiler records any raised
    /// budget in the IR assumptions, so it reaches reports and the IR digest.
    pub fn for_mappings_approved(max_expr_nodes: usize, max_type_nodes: usize) -> Self {
        let base = Self::for_mappings();
        Limits {
            max_expr_nodes: max_expr_nodes.max(base.max_expr_nodes),
            max_type_nodes: max_type_nodes.max(base.max_type_nodes),
            ..base
        }
    }
}
