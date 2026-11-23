# Plan: Schema import and drift

- `crates/import`: one module per format, `drift.rs` for revision diffs with role-aware severity
- Limits (10 MiB, 1000 nodes, ref depth 32) enforced before parsing
