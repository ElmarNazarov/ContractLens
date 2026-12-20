# Plan: Schema import and drift

- `crates/import`: one module per format, `drift.rs` for revision diffs with role-aware severity
- Raw document limits (`Limits::for_schema_documents`: 10 MiB, 200k parse nodes, nesting depth
  32) are enforced while parsing. Nesting that a format expresses inside one value (GraphQL
  `[[...]]`, OData `Collection(Collection(...))`, chains of approved remote `$ref`s) is bounded by
  the same depth limit and fails with `LIMIT_DEPTH`, never by the stack.
- Typed schema node budget (CL-NFR-02 "1000 nodes default"): every imported IR, plugin output
  included (`contractlens_import::finalize`), may hold at most 1000 typed nodes (type nodes of all
  entities plus enum values), else `LIMIT_NODES`. Only an approved schema limits profile
  (`schemaLimits: {maxSchemaNodes, approvedBy, reason}` in the project file) raises it, up to the
  raw parse budget; the profile is recorded in the revision as a `SCHEMA_LIMITS_PROFILE` info
  diagnostic, so it is part of the revision digest.
- Reference checks (ref depth 32, cycles, unresolved refs) expand at most 10k nodes per entity and
  100k per document (`MAX_TOTAL_EXPANSION`); entities left unchecked are reported
  (`SCHEMA_EXPANSION_BUDGET`). Drift expands only entities whose reachable definitions changed,
  under the same total budget, and reports what it could not examine as a breaking
  `diff_incomplete` change. The server runs imports and diffs on the blocking pool and computes
  the diff once per drift check.
- Entity names are distinct by construction: colliding definitions, generated OpenAPI payload
  names and root titles get `name_2`, ...; ambiguous SQL tables are `schema_table`, an enum type
  named like a table is `name_type`, ambiguous OData types are `Namespace_Name`; each renaming is
  a `SCHEMA_NAME_COLLISION` warning.
- Drift impact classes: breaking, narrowing, widening, reverify (meaning metadata and
  deprecation changed, values unchanged), neutral. Drift results list, per affected mapping
  change, the obligation ids and mapping nodes it can invalidate; nothing is re-verified or
  accepted automatically.
