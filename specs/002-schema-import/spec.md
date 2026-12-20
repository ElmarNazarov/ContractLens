# 002-schema-import: Schema import and drift

## Scope

JSON Schema, OpenAPI, GraphQL SDL, SQL DDL, OData CSDL and typed CSV become SchemaIR with source locations; unknown constructs are kept as opaque; remote refs are denied unless pinned.

## Requirements

| ID | Requirement | Status |
|---|---|---|
| CL-FR-02 | Immutable schema catalog — hash source schema and version, source URI scope; resolve refs only authorized | verified |
| CL-FR-03 | JSON Schema and OpenAPI import — normalized typed shapes, supported constraints, unknown constructs flagged, source locations | verified |
| CL-FR-04 | GraphQL SDL import — objects/enums/nullability/list variants, recursion unsupported unless bounded | verified |
| CL-FR-05 | DDL import — Postgres/MySQL declarative types/constraints subset, no SQL execution | verified |
| CL-FR-06 | OData and tabular adapters — approved metadata and declared CSV types, examples, no network implicit | verified |
| CL-FR-26 | Schema drift analysis — compare revisions, impacted paths/obligations, regenerate/retire stale proof, CI status | verified |
| CL-NFR-02 | Parse max 10MiB schema, 1000 nodes default, bounded ref depth 32, cycles detected; larger caps approved, no uncontrolled expansion | verified |
| CL-T-02 | remote $ref denied by default, allowed local hash refs deterministic (FR02) | verified |
| CL-T-03 | OpenAPI/JSON Schema import required/nullable/enums and unknown keywords retained (FR03) | verified |
| CL-T-04 | GraphQL SDL nested list/nullability, recursive unsupported flagged (FR04) | verified |
| CL-T-05 | DDL import numeric constraints without executing malicious SQL (FR05) | verified |
| CL-T-06 | OData/CSV fixture typed schema; unknown format/culture explicit (FR06) | verified |
| CL-T-25 | source/target drift changes enum/scale, invalidates relevant proofs and artifacts (FR26) | verified |

## Known gaps

None recorded in the RTM.

None recorded in the RTM.

Non-goals and decisions are recorded in `decisions.md`.
