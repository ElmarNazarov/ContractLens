# Plan: Canonical types, mapping DSL, type checker, IR and interpreter

- `crates/core`: `schema.rs` types, `dsl.rs` parser with spans and limits, `typecheck.rs`, `ir.rs` canonical IR, `interp.rs`, `inverse.rs`, lens put/get
- Typed errors (`E_*`) with source spans; no eval, shell or network operations exist in the grammar
