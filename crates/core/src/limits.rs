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
    /// Maximum number of expression nodes in one mapping.
    pub max_expr_nodes: usize,
    /// Maximum JSON payload size accepted by the runtime.
    pub max_payload_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_bytes: 10 * 1024 * 1024,
            max_nodes: 1000,
            max_depth: 32,
            max_expr_nodes: 10_000,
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
}
