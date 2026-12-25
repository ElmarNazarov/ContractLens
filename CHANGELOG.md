# Changelog

All notable changes are listed here. Versions follow SemVer.

## 0.1.0-rc.1

First feature-complete build against the Master spec.

### Fixed

- `totality` could be PROVED for nested decimals of different scales although the runtime fails with
  `E_OVERFLOW`; the overflow check is now part of the encoding at every depth.
- Drift of a type that is referenced by the members of a GraphQL union is reported for every entity that
  uses the union, and the typed node budget counts nullable items and the cases of tagged unions.
- A mapping could be PROVED although `null` breaks it, because of two JSON Schema and OpenAPI import errors:
  a field whose `$ref` or `allOf` leads to a definition that accepts null was imported as not nullable, and
  a field whose `type`, `enum`, `const` or `oneOf` disagree about null was imported as nullable. A field is
  now nullable only when all of its keywords accept null; what cannot be settled is widened and retained.
  Import such schemas and verify their mappings again.
- A field whose schema has `properties` but no `type` accepts null; it was imported as not nullable, so a mapping
  could be PROVED although null breaks it. A source whose whole record may be null, or may be something other
  than an object, now says so in the report.
- `const` next to `enum`, and an `enum` whose values do not have the declared `type`, are no longer ignored.
- A PostgreSQL `timestamptz(p)` precision is no longer ignored at import.
- Narrowing a domain by `closed`, `decimalScale`, `minMinor` or `maxMinor` now needs a domain reviewer like
  every other weakening.
- Adding or comparing amounts whose currencies are in different fields is refused, and so is a decimal bound
  that cannot be read exactly.
- Web UI: a policy change refused because someone else changed the policy first now says so; the form was
  replaced without a word. After proposing annotations, the author is no longer offered their approval.
  Replacing or forgetting the access token drops what was read with it.

### Added

- `just contract-compat` and CI compare the published contracts with the previous release and fail on
  breaking changes that are not listed with a reason in `specs/contract-breaks.json`.
- `just perf` measures the numeric performance targets (parse/check, compile, transform throughput,
  API latency under load, restore times) and records the machine, load and build profile.
- Canonical type system with distinct missing and null, exact scaled decimals, enums, identifiers,
  bounded vectors and records.
- Mapping DSL with spans and limits, type checker, canonical transform IR, reference interpreter,
  inverse synthesis and lens mode with an approved complement.
- Schema importers: JSON Schema, OpenAPI 3.0/3.1, GraphQL SDL, PostgreSQL/MySQL DDL, OData CSDL,
  typed CSV; schema drift with role-aware severity. Nullable list items, timestamp precision and
  single-class patterns (as charsets with length bounds) are imported where the source states them.
- Verifier: separate obligations, SMT-LIB encoding for Z3, interpreter-validated and minimized
  counterexamples, empirical fallback, multi-hop composition, deterministic repair suggestions.
- Declared invariants (`invariants`) and preserved relations (`preserve` with `to` and `relation`)
  between a source value and its output, each a separate obligation.
- Tagged unions with `match_tag`, nullable list items, `lookup`, bounded `join` with a declared loss,
  fixed-offset time zones and a certified regular-expression subset.
- WASM runtime and sandboxed host (Wasmtime), Python and TypeScript wrappers, Ed25519-signed contract bundles
  with offline verification and replay.
- CLI with stable exit codes and six reference examples.
- REST API v1 with file or PostgreSQL storage, roles and separation of duties, idempotency, SSE job
  events, signed webhooks, approval revocation and audit export.
- MCP server on the official SDK (stdio and authenticated Streamable HTTP).
- Optional AI suggestion worker, off by default, with redaction.
- Python and TypeScript SDKs; Next.js web UI in English and Russian.
- Docker images, Compose team stack, Helm chart, GitHub workflow and GitLab template.
- S3 or file artifact store, versioned migrations, retention with legal hold, verified backups and a
  timed restore drill.
- Published JSON Schemas for mapping documents, loss policies, fixtures, both IRs, obligations and
  reports, and a reviewed snapshot of the MCP tools, all generated from the code.
- ContractLensBench: 226 labelled cases over every supported schema format, with holdout, runner and
  rename, property-test and suggestion baselines.
- Sandboxed, digest-pinned schema-import plugins with an Avro reference plugin.
- Runtime-adapter plugins: typed operations a mapping calls with `op: plugin`, never proved, with a
  GTIN reference plugin; `contractlens plugin inspect` and a contract suite, `contractlens plugin test`.
- Operator-installed, pinned plugins on the server (`plugins` in the server configuration).
- Requirements extraction, traceability matrix and SDD gate (`scripts/spec`).
