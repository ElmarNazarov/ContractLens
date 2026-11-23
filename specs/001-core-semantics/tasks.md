# Tasks: Canonical types, mapping DSL, type checker, IR and interpreter

| Task | Requirement | Verification |
|---|---|---|
| Implement and test CL-FR-07 | CL-FR-07 | `crates/core/tests/semantics.rs::null_missing_and_empty_are_distinct`; `crates/core/src/decimal.rs::parse_and_format`; `crates/core/tests/semantics.rs::rounding_and_overflow_are_exact` |
| Implement and test CL-FR-08 | CL-FR-08 | `crates/cli/src/project.rs`; `examples/decimal-units` |
| Implement and test CL-FR-11 | CL-FR-11 | `crates/core/src/dsl.rs::rejects_shell_op_with_span`; `crates/core/src/dsl.rs::enforces_node_limit`; `crates/core/src/srcmap.rs::rejects_unsafe_constructs` |
| Implement and test CL-FR-12 | CL-FR-12 | `crates/core/tests/semantics.rs::typechecker_rejects_unsafe_mappings` |
| Implement and test CL-FR-13 | CL-FR-13 | `crates/core/tests/semantics.rs::status_collision_mapping_compiles_and_runs`; `crates/core/src/interp.rs::equality_is_numeric`; `scripts/e2e.sh` |
| Implement and test CL-FR-14 | CL-FR-14 | `crates/core/tests/semantics.rs::rounding_and_overflow_are_exact`; `crates/core/src/decimal.rs::rounding_modes`; `crates/verify/tests/verify.rs::decimal_minor_units_need_a_domain_rule`; `bench/cases/B4-inexact-1` |
| Implement and test CL-FR-15 | CL-FR-15 | `crates/verify/tests/verify.rs::null_and_missing_collapse_is_detected`; `examples/serial-cardinality`; `bench/cases/B5-first-item-3` |
| Implement and test CL-FR-16 | CL-FR-16 | `crates/core/tests/semantics.rs::inverse_synthesis_round_trips`; `crates/core/tests/semantics.rs::non_injective_enum_has_no_synthesized_inverse` |
| Implement and test CL-FR-17 | CL-FR-17 | `crates/core/tests/semantics.rs::lens_complement_put_get_and_stale_snapshot`; `crates/core/tests/semantics.rs::complement_is_denied_by_default_and_pii_needs_approval`; `crates/verify/tests/verify.rs::lens_laws` |
| Implement and test CL-NFR-07 | CL-NFR-07 | `crates/core/src/dsl.rs::enforces_node_limit` |
| Implement and test CL-T-07 | CL-T-07 | `crates/core/tests/semantics.rs::null_missing_and_empty_are_distinct` |
| Implement and test CL-T-10 | CL-T-10 | `crates/core/src/dsl.rs::rejects_shell_op_with_span`; `crates/core/src/dsl.rs::enforces_node_limit` |
| Implement and test CL-T-11 | CL-T-11 | `crates/core/tests/semantics.rs::typechecker_rejects_unsafe_mappings` |
| Implement and test CL-T-12 | CL-T-12 | `crates/core/tests/semantics.rs::status_collision_mapping_compiles_and_runs` |
| Implement and test CL-T-13 | CL-T-13 | `crates/core/tests/semantics.rs::rounding_and_overflow_are_exact`; `crates/verify/tests/verify.rs::decimal_minor_units_need_a_domain_rule` |
| Implement and test CL-T-17 | CL-T-17 | `crates/core/tests/semantics.rs::lens_complement_put_get_and_stale_snapshot`; `crates/verify/tests/verify.rs::lens_laws` |
