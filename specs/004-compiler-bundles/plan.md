# Plan: WASM runtime, wrappers and signed bundles

- `crates/wasm-runtime` (interpreter compiled to wasm32), `crates/compile` (`host.rs` sandbox, `wrappers.rs`, `bundle.rs`)
- Differential self-test against the interpreter on every compile
