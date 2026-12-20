# Plan: Obligations, SMT encoding, witnesses and repairs

- `crates/verify`: `obligations.rs`, `smt.rs`, `solver.rs`, `witness.rs`, `conformance.rs`, `repair.rs`
- `crates/core/src/invariant.rs`: declared invariants and relations, compiled to expressions over `{src, out}`
- ADR-0002: solver as a separate process with time and memory caps
