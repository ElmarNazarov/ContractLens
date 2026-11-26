//! Bounded schema importers (CL-FR-02..06). Every importer:
//! * works offline on bytes supplied by the caller (no implicit network, no SQL execution),
//! * enforces size/node/depth limits,
//! * produces the canonical [`SchemaIr`] with source pointers,
//! * retains every construct it cannot model as `Opaque` types or [`OpaqueConstraint`]s.
pub mod csv;
pub mod drift;
pub mod graphql;
pub mod jsonschema;
pub mod odata;
pub mod sqlddl;

use contractlens_core::diag::Diagnostic;
use contractlens_core::limits::Limits;
use contractlens_core::schema::SchemaIr;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Format {
    JsonSchema,
    OpenApi,
    Graphql,
    SqlDdl,
    Odata,
    Csv,
    /// Already-normalized ContractLens schema IR.
    SchemaIr,
}

impl Format {
    pub fn parse(s: &str) -> Option<Format> {
        Some(match s {
            "jsonschema" | "json-schema" => Format::JsonSchema,
            "openapi" => Format::OpenApi,
            "graphql" | "gql" => Format::Graphql,
            "sql" | "ddl" | "sql-ddl" | "sqlddl" | "postgres" | "mysql" => Format::SqlDdl,
            "odata" | "csdl" => Format::Odata,
            "csv" => Format::Csv,
            "schema-ir" | "ir" => Format::SchemaIr,
            _ => return None,
        })
    }
    pub fn name(&self) -> &'static str {
        match self {
            Format::JsonSchema => "jsonschema",
            Format::OpenApi => "openapi",
            Format::Graphql => "graphql",
            Format::SqlDdl => "sql-ddl",
            Format::Odata => "odata",
            Format::Csv => "csv",
            Format::SchemaIr => "schema-ir",
        }
    }
}

/// Guess the format from file name and content. Detection is a convenience; callers may pin it.
pub fn detect(file_name: &str, text: &str) -> Option<Format> {
    let lower = file_name.to_ascii_lowercase();
    let head: String = text.chars().take(4096).collect();
    if lower.ends_with(".graphql") || lower.ends_with(".gql") {
        return Some(Format::Graphql);
    }
    if lower.ends_with(".sql") {
        return Some(Format::SqlDdl);
    }
    if lower.ends_with(".csv") {
        return Some(Format::Csv);
    }
    if lower.ends_with(".xml") || lower.ends_with(".edmx") || head.contains("<edmx:Edmx") {
        return Some(Format::Odata);
    }
    if head.contains("contractlens.schema-ir/") {
        return Some(Format::SchemaIr);
    }
    if head.contains("\"openapi\"") || head.contains("openapi:") || head.contains("\"swagger\"") {
        return Some(Format::OpenApi);
    }
    if lower.ends_with(".json") || lower.ends_with(".yaml") || lower.ends_with(".yml") {
        return Some(Format::JsonSchema);
    }
    None
}

/// Externally referenced documents explicitly approved by the owner, pinned by digest.
#[derive(Clone, Debug, Default)]
pub struct ImportOptions {
    pub limits: Limits,
    /// uri -> (expected sha256 digest, document text). Anything not listed is denied.
    pub approved_refs: BTreeMap<String, (String, String)>,
    /// CSV only: infer column types from sample rows when the header is untyped.
    pub csv_infer: bool,
}

impl ImportOptions {
    pub fn new() -> Self {
        ImportOptions {
            limits: Limits::for_schema_documents(),
            ..Default::default()
        }
    }
}

/// Import a schema document. Returns the schema IR (with warnings inside `diagnostics`)
/// or the blocking diagnostics.
pub fn import(
    name: &str,
    text: &str,
    format: Format,
    opts: &ImportOptions,
) -> Result<SchemaIr, Vec<Diagnostic>> {
    if text.len() > opts.limits.max_bytes {
        return Err(vec![Diagnostic::error(
            "LIMIT_BYTES",
            "",
            format!(
                "schema is {} bytes; limit is {}",
                text.len(),
                opts.limits.max_bytes
            ),
        )]);
    }
    let digest = contractlens_core::digest::sha256(text.as_bytes());
    match format {
        Format::JsonSchema => jsonschema::import(name, text, &digest, false, opts),
        Format::OpenApi => jsonschema::import(name, text, &digest, true, opts),
        Format::Graphql => graphql::import(name, text, &digest, opts),
        Format::SqlDdl => sqlddl::import(name, text, &digest, opts),
        Format::Odata => odata::import(name, text, &digest, opts),
        Format::Csv => csv::import(name, text, &digest, opts),
        Format::SchemaIr => {
            let p = contractlens_core::srcmap::parse(text, &opts.limits).map_err(|d| vec![d])?;
            let s: SchemaIr = serde_json::from_value(p.value)
                .map_err(|e| vec![Diagnostic::error("SCHEMA_IR_SHAPE", "", e.to_string())])?;
            if s.kind != contractlens_core::SCHEMA_IR_VERSION {
                return Err(vec![Diagnostic::error(
                    "SCHEMA_IR_VERSION",
                    "/kind",
                    format!("unsupported schema IR kind '{}'", s.kind),
                )]);
            }
            Ok(s)
        }
    }
}

/// Compare two exact decimal literals; `None` if either does not parse or cannot be rescaled.
pub(crate) fn dec_cmp(a: &str, b: &str) -> Option<std::cmp::Ordering> {
    use contractlens_core::decimal::{parse_decimal, rescale_exact};
    let (ua, sa) = parse_decimal(a).ok()?;
    let (ub, sb) = parse_decimal(b).ok()?;
    let s = sa.max(sb);
    Some(rescale_exact(ua, sa, s)?.cmp(&rescale_exact(ub, sb, s)?))
}

/// Check that the resolved entity graph has no reference cycles deeper than the limit and
/// that every reference resolves; adds diagnostics to the schema.
pub(crate) fn finish(mut s: SchemaIr) -> SchemaIr {
    use contractlens_core::schema::Ty;
    let names: Vec<String> = s.entities.keys().cloned().collect();
    let mut diags = vec![];
    for n in &names {
        if let Ok(t) = s.resolve_entity(Some(n)) {
            for (p, reason) in t.opaque_parts() {
                if reason.starts_with("recursive")
                    || reason.starts_with("unresolved")
                    || reason.starts_with("reference depth")
                {
                    diags.push(Diagnostic::warning(
                        "SCHEMA_REF",
                        format!("{n}/{p}"),
                        reason,
                    ));
                }
            }
        }
        if let Some(Ty::Opaque { reason }) = s.entities.get(n) {
            diags.push(Diagnostic::warning(
                "SCHEMA_OPAQUE_ENTITY",
                n.clone(),
                reason.clone(),
            ));
        }
    }
    s.diagnostics.extend(diags);
    s
}
