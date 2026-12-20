# Changelog

All notable changes are listed here. Versions follow SemVer once the first release is tagged.

## Unreleased

First feature-complete build against the Master spec.

### Added

- `just perf` measures the numeric performance targets (parse/check, compile, transform throughput,
  API latency under load, restore times) and records the machine, load and build profile.
- Canonical type system with distinct missing and null, exact scaled decimals, enums, identifiers,
  bounded vectors and records.
- Mapping DSL with spans and limits, type checker, canonical transform IR, reference interpreter,
  inverse synthesis and lens mode with an approved complement.
- Schema importers: JSON Schema, OpenAPI 3.0/3.1, GraphQL SDL, PostgreSQL/MySQL DDL, OData CSDL,
  typed CSV; schema drift with role-aware severity.
- Verifier: separate obligations, SMT-LIB encoding for Z3, interpreter-validated and minimized
  counterexamples, empirical fallback, multi-hop composition, deterministic repair suggestions.
- Declared invariants (`invariants`) and preserved relations (`preserve` with `to` and `relation`)
  between a source value and its output, each a separate obligation.
- WASM runtime and sandboxed host, Python and TypeScript wrappers, Ed25519-signed contract bundles
  with offline verification and replay.
- CLI with stable exit codes and six reference examples.
- REST API v1 with file or PostgreSQL storage, roles and separation of duties, idempotency, SSE job
  events, signed webhooks, approval revocation and audit export.
- MCP server on the official SDK (stdio and authenticated Streamable HTTP).
- Optional AI suggestion worker, off by default, with redaction.
- Python and TypeScript SDKs; Next.js web UI in English and Russian.
- Docker images, Compose team stack, Helm chart, GitHub workflow and GitLab template, backup script.
- Published JSON Schemas for mapping documents, loss policies, fixtures, both IRs, obligations and
  reports, and a reviewed snapshot of the MCP tools, all generated from the code.
- ContractLensBench: 100 labelled cases with holdout and runner.
- Sandboxed, digest-pinned schema-import plugins with an Avro reference plugin.
- Runtime-adapter plugins: typed operations a mapping calls with `op: plugin`, never proved, with a
  GTIN reference plugin; `contractlens plugin inspect` and a contract suite, `contractlens plugin test`.
- Operator-installed, pinned plugins on the server (`plugins` in the server configuration).
- Requirements extraction, traceability matrix and SDD gate (`scripts/spec`).
