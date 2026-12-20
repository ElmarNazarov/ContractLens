# 002-schema-import: Schema import and drift

## Scope

JSON Schema, OpenAPI, GraphQL SDL, SQL DDL, OData CSDL and typed CSV become SchemaIR with source locations; unknown constructs are kept as opaque; remote refs are denied unless pinned.

## Requirements

| ID | Requirement | Status |
|---|---|---|
| CL-FR-02 | Immutable schema catalog — hash source schema and version, source URI scope; resolve refs only authorized | covered |
| CL-FR-03 | JSON Schema and OpenAPI import — normalized typed shapes, supported constraints, unknown constructs flagged, source locations | covered |
| CL-FR-04 | GraphQL SDL import — objects/enums/nullability/list variants, recursion unsupported unless bounded | covered |
| CL-FR-05 | DDL import — Postgres/MySQL declarative types/constraints subset, no SQL execution | covered |
| CL-FR-06 | OData and tabular adapters — approved metadata and declared CSV types, examples, no network implicit | covered |
| CL-FR-26 | Schema drift analysis — compare revisions, impacted paths/obligations, regenerate/retire stale proof, CI status | partial (see known gaps) |
| CL-NFR-02 | Parse max 10MiB schema, 1000 nodes default, bounded ref depth 32, cycles detected; larger caps approved, no uncontrolled expansion | partial (see known gaps) |
| CL-T-02 | remote $ref denied by default, allowed local hash refs deterministic (FR02) | covered |
| CL-T-03 | OpenAPI/JSON Schema import required/nullable/enums and unknown keywords retained (FR03) | covered |
| CL-T-04 | GraphQL SDL nested list/nullability, recursive unsupported flagged (FR04) | covered |
| CL-T-05 | DDL import numeric constraints without executing malicious SQL (FR05) | covered |
| CL-T-06 | OData/CSV fixture typed schema; unknown format/culture explicit (FR06) | covered |
| CL-T-25 | source/target drift changes enum/scale, invalidates relevant proofs and artifacts (FR26) | covered |

## Known gaps

- Server projects have no schema limits profile yet: server imports always use the default typed
  node budget (the CLI project file accepts `schemaLimits`).
- Drift lists impacted obligations but does not queue re-verification jobs; re-verification stays
  an explicit reviewer action.
- Request/response-specific shapes for OpenAPI `readOnly`/`writeOnly` are not generated: such
  properties are optional in the payload type and retained as unsupported.
- Plugin output (Avro) does not yet pass through the shared `finalize` step on the host, and the
  plugin's informational `diagnostics` are not yet copied into the revision.
- `csv::row_to_json` converts rows strictly, but no runtime CSV input path uses it yet.
- Numeric narrowing is reported as import diagnostics (`SCHEMA_NUMERIC_NARROWED`,
  `DECIMAL_PRECISION_DEFAULT`); verification reports do not list it under `narrowed` yet.

Non-goals and decisions are recorded in `decisions.md`.
