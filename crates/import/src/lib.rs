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
use contractlens_core::schema::{SchemaIr, Ty};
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

/// Default budget of typed schema nodes per document (CL-NFR-02 "1000 nodes default"): every
/// type node of the imported IR (records, field types, list items, references, scalars) plus
/// every enum value. The raw document parse budget ([`Limits::max_nodes`] of
/// [`Limits::for_schema_documents`]) is separate and larger because raw documents also carry
/// descriptions and examples. Only an approved [`SchemaLimitsProfile`] changes this budget.
pub const DEFAULT_MAX_SCHEMA_NODES: usize = 1000;

/// Total number of type nodes that the reference checks of one document may expand, shared by
/// all its entities (each entity is also capped at
/// [`contractlens_core::schema::MAX_EXPANDED_NODES`]).
pub const MAX_TOTAL_EXPANSION: usize = 10 * contractlens_core::schema::MAX_EXPANDED_NODES;

/// An owner-approved typed-node budget for schema documents (CL-NFR-02 "larger caps approved").
/// It is recorded in the imported IR as a `SCHEMA_LIMITS_PROFILE` diagnostic, so the revision
/// (and its digest) shows which budget it was imported under.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SchemaLimitsProfile {
    /// Typed schema node budget (see [`DEFAULT_MAX_SCHEMA_NODES`]).
    pub max_schema_nodes: usize,
    /// Who approved the profile; required.
    pub approved_by: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Import options. Externally referenced documents must be explicitly approved by the owner and
/// pinned by digest.
#[derive(Clone, Debug, Default)]
pub struct ImportOptions {
    pub limits: Limits,
    /// uri -> (expected sha256 digest, document text). Anything not listed is denied.
    pub approved_refs: BTreeMap<String, (String, String)>,
    /// CSV only: infer column types from sample rows when the header is untyped.
    pub csv_infer: bool,
    /// Approved typed-node budget; `None` means [`DEFAULT_MAX_SCHEMA_NODES`].
    pub schema_limits: Option<SchemaLimitsProfile>,
}

impl ImportOptions {
    pub fn new() -> Self {
        ImportOptions {
            limits: Limits::for_schema_documents(),
            ..Default::default()
        }
    }

    /// The typed schema node budget in effect.
    pub fn max_schema_nodes(&self) -> usize {
        self.schema_limits
            .as_ref()
            .map_or(DEFAULT_MAX_SCHEMA_NODES, |p| p.max_schema_nodes)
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
    check_profile(opts)?;
    let digest = contractlens_core::digest::sha256(text.as_bytes());
    let s = match format {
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
    }?;
    finalize(s, opts)
}

fn check_profile(opts: &ImportOptions) -> Result<(), Vec<Diagnostic>> {
    if let Some(p) = &opts.schema_limits {
        if p.approved_by.trim().is_empty() {
            return Err(vec![Diagnostic::error(
                "LIMITS_PROFILE_UNAPPROVED",
                "",
                "a schema limits profile must name who approved it (approvedBy)",
            )]);
        }
        let cap = Limits::for_schema_documents().max_nodes;
        if p.max_schema_nodes == 0 || p.max_schema_nodes > cap {
            return Err(vec![Diagnostic::error(
                "LIMITS_PROFILE_INVALID",
                "",
                format!("maxSchemaNodes must be between 1 and the document parse budget {cap}"),
            )]);
        }
    }
    Ok(())
}

/// Typed schema nodes of a type (see [`DEFAULT_MAX_SCHEMA_NODES`]).
fn typed_nodes(t: &Ty) -> usize {
    let mut n = 0usize;
    let mut stack = vec![t];
    while let Some(t) = stack.pop() {
        n += 1;
        match t {
            Ty::Record { fields, .. } => stack.extend(fields.iter().map(|f| &f.ty)),
            Ty::Vector { item, .. } => stack.push(item),
            Ty::Nullable { of } => stack.push(of),
            // The tag of a case is a value of the discriminator, like an enum value.
            Ty::TaggedUnion { cases, .. } => {
                n += cases.len();
                stack.extend(cases.iter().map(|c| &c.ty));
            }
            Ty::Enum { values } => n += values.len(),
            _ => {}
        }
    }
    n
}

/// Shared last step of every import (also for plugin-produced IR): enforce the typed schema
/// node budget, record an approved limits profile, then check the reference graph (recursive,
/// unresolved and too-deep references, opaque entities) under a total expansion budget.
pub fn finalize(mut s: SchemaIr, opts: &ImportOptions) -> Result<SchemaIr, Vec<Diagnostic>> {
    check_profile(opts)?;
    let max = opts.max_schema_nodes();
    let mut n = 0usize;
    for t in s.entities.values() {
        n = n.saturating_add(typed_nodes(t));
    }
    if n > max {
        return Err(vec![Diagnostic::error(
            "LIMIT_NODES",
            "",
            format!(
                "schema has {n} typed nodes; the limit is {max} (raise it only through an approved schema limits profile)"
            ),
        )]);
    }
    if let Some(p) = &opts.schema_limits {
        s.diagnostics.push(Diagnostic::info(
            "SCHEMA_LIMITS_PROFILE",
            "",
            format!(
                "typed schema node budget {} (default {DEFAULT_MAX_SCHEMA_NODES}) approved by {}{}",
                p.max_schema_nodes,
                p.approved_by,
                p.reason
                    .as_deref()
                    .map(|r| format!(": {r}"))
                    .unwrap_or_default()
            ),
        ));
    }
    Ok(finish(s))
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
/// that every reference resolves; adds diagnostics to the schema. The expansion work is bounded
/// by [`MAX_TOTAL_EXPANSION`] for the whole document; entities left unchecked are reported.
/// Public so that schema-import plugins (`contractlens_compile::plugin`) get the same checks.
pub fn finish(mut s: SchemaIr) -> SchemaIr {
    let names: Vec<String> = s.entities.keys().cloned().collect();
    let mut diags = vec![];
    let mut total = MAX_TOTAL_EXPANSION;
    for (i, n) in names.iter().enumerate() {
        if total == 0 {
            diags.push(Diagnostic::warning(
                "SCHEMA_EXPANSION_BUDGET",
                "",
                format!(
                    "reference checks stopped: the expansion budget ({MAX_TOTAL_EXPANSION} type nodes) is exhausted; {} of {} entities were not checked for recursive or unresolved references",
                    names.len() - i,
                    names.len()
                ),
            ));
            break;
        }
        if let Ok(t) = s.resolve_entity_budgeted(Some(n), &mut total) {
            for (p, reason) in t.opaque_parts() {
                if reason.starts_with("recursive")
                    || reason.starts_with("unresolved")
                    || reason.starts_with("reference depth")
                    || reason.starts_with("type expansion node budget")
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

/// The strongly connected component of every entity in the reference graph: two entities have
/// the same one exactly when each reaches the other.
fn components(s: &SchemaIr) -> BTreeMap<String, usize> {
    let names: Vec<&String> = s.entities.keys().collect();
    let index: BTreeMap<&String, usize> = names.iter().enumerate().map(|(i, n)| (*n, i)).collect();
    let mut next = vec![vec![]; names.len()];
    let mut prev = vec![vec![]; names.len()];
    for (i, t) in s.entities.values().enumerate() {
        let mut r = vec![];
        drift::refs(t, &mut r);
        r.sort();
        r.dedup();
        for j in r.iter().filter_map(|n| index.get(n).copied()) {
            next[i].push(j);
            prev[j].push(i);
        }
    }
    // Kosaraju: finishing order of the graph, then the reversed graph in reverse order.
    let mut order = vec![];
    let mut seen = vec![false; names.len()];
    for root in 0..names.len() {
        if std::mem::replace(&mut seen[root], true) {
            continue;
        }
        let mut stack = vec![(root, 0usize)];
        while let Some((i, k)) = stack.last_mut() {
            match next[*i].get(*k) {
                Some(&j) => {
                    *k += 1;
                    if !std::mem::replace(&mut seen[j], true) {
                        stack.push((j, 0));
                    }
                }
                None => {
                    order.push(*i);
                    stack.pop();
                }
            }
        }
    }
    let mut comp = vec![usize::MAX; names.len()];
    for (c, root) in order.into_iter().rev().enumerate() {
        let mut stack = vec![root];
        while let Some(i) = stack.pop() {
            if comp[i] == usize::MAX {
                comp[i] = c;
                stack.extend(&prev[i]);
            }
        }
    }
    names.into_iter().cloned().zip(comp).collect()
}

/// Turn every list with nullable items whose item is a reference that cannot be read (recursive,
/// unresolved or an opaque entity) into one opaque field, and return the (entity, field) pairs
/// changed. The runtime skips an opaque field, but refuses every item of a list of opaque items.
pub(crate) fn keep_unreadable_lists_opaque(
    s: &mut SchemaIr,
    reason: &str,
) -> Vec<(String, String)> {
    fn leaf(t: &Ty) -> &Ty {
        match t {
            Ty::Vector { item, .. } => leaf(item),
            Ty::Nullable { of } => leaf(of),
            t => t,
        }
    }
    fn go(t: &mut Ty, unreadable: &dyn Fn(&Ty) -> bool, reason: &str) -> bool {
        match t {
            Ty::Vector { item, .. } => match &mut **item {
                Ty::Nullable { of } if unreadable(leaf(of)) => {
                    *t = Ty::Opaque {
                        reason: reason.into(),
                    };
                    true
                }
                Ty::Nullable { of } => go(of, unreadable, reason),
                item => go(item, unreadable, reason),
            },
            _ => false,
        }
    }
    let comp = components(s);
    let opaque: Vec<String> = s
        .entities
        .iter()
        .filter(|(_, t)| matches!(t, Ty::Opaque { .. }))
        .map(|(n, _)| n.clone())
        .collect();
    let mut changed = vec![];
    for (n, t) in s.entities.iter_mut() {
        let Ty::Record { fields, .. } = t else {
            continue;
        };
        let unreadable = |t: &Ty| match t {
            Ty::Ref { name } => match comp.get(name) {
                Some(c) => comp[n] == *c || opaque.binary_search(name).is_ok(),
                None => true,
            },
            _ => false,
        };
        for f in fields {
            if go(&mut f.ty, &unreadable, reason) {
                changed.push((n.clone(), f.name.clone()));
            }
        }
    }
    changed
}

/// A deterministic entity name derived from `base` that is not in `taken`: `base` itself when
/// free, else `base_2`, `base_3`, ...
pub(crate) fn fresh_name(base: &str, taken: &dyn Fn(&str) -> bool) -> String {
    if !taken(base) {
        return base.to_string();
    }
    let mut i = 2usize;
    loop {
        let n = format!("{base}_{i}");
        if !taken(&n) {
            return n;
        }
        i += 1;
    }
}

/// Line starts of a text, for turning byte offsets into 1-based line numbers.
pub(crate) fn line_starts(text: &str) -> Vec<usize> {
    std::iter::once(0)
        .chain(text.match_indices('\n').map(|(i, _)| i + 1))
        .collect()
}

/// 1-based line of byte offset `pos`.
pub(crate) fn line_of(starts: &[usize], pos: usize) -> usize {
    match starts.binary_search(&pos) {
        Ok(i) => i + 1,
        Err(i) => i,
    }
}
