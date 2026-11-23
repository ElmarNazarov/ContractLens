# ADR-0001: Merge logical packages into a small set of crates

Status: proposed. Spec §10 allows merging logical packages by ADR while keeping contract boundaries.

- `contractlens-core`: schema IR, types, DSL parser/AST, type checker, transform IR, interpreter, inverse synthesis. No IO, clock, randomness or network, so it compiles to `wasm32-unknown-unknown` unchanged.
- `contractlens-import`: JSON Schema/OpenAPI, GraphQL SDL, SQL DDL, OData CSDL, CSV importers and schema drift.
- `contractlens-verify`: obligations, SMT-LIB encoder, solver supervisor, witness validation/minimization, empirical fallback, composition.
- `contractlens-compile`: WASM runtime packaging, Python/TypeScript wrapper generation, contract bundles.
- `contractlens-cli`: also hosts the shared engine library (`contractlens_engine`: project
  discovery, check/verify/compile pipeline, local result store) that the server reuses, plus the
  `contractlens-bench` runner. Keeping it here avoids an extra crate with a single consumer.
- `contractlens-server`: REST API, auth, storage, worker.
- `contractlens-wasm-runtime`: the interpreter compiled to `wasm32-unknown-unknown`.
- `plugins/*`: plugin crates built to import-free WASM (no separate ADR; they follow the plugin ABI in
  `crates/compile/src/plugin.rs`).

Trade-off: fewer crates means fewer compile units; module boundaries keep the interfaces from spec §6.
