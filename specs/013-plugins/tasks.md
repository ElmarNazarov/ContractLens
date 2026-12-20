# Tasks: Plugins

| Task | Requirement | Verification |
|---|---|---|
| Implement and test CL-FR-35 | CL-FR-35 | `crates/cli/tests/plugin.rs::avro_plugin_is_sandboxed_and_pinned`; `plugins/avro` |
| Implement and test CL-T-31 | CL-T-31 | `services/ai-worker/tests/test_worker.py::test_off_by_default`; `crates/cli/tests/plugin.rs::avro_plugin_is_sandboxed_and_pinned` |
| Runtime adapters: manifest, grant, ABI, limits, strict results | CL-FR-35 | `crates/compile/tests/plugin_adapter.rs::results_are_validated_strictly`; `crates/compile/tests/plugin_adapter.rs::limits_cancel_and_budget_are_typed`; `crates/compile/tests/plugin_adapter.rs::unusable_plugins_are_refused_at_load`; `plugins/gtin` |
| Plugin operations are UNKNOWN, tested separately | CL-T-31 | `crates/verify/tests/plugin_ops.rs`; `crates/cli/tests/plugin_adapter.rs::a_plugin_operation_is_unknown_and_blocks_verified_gates` |
| Contract suite for plugin authors | CL-FR-35 | `crates/compile/tests/plugin_adapter.rs::reference_plugins_pass_the_contract_suite`; `crates/compile/tests/plugin_adapter.rs::the_suite_fails_bad_plugins` |
| Operator-installed plugins on the server | CL-FR-35, CL-T-31 | `crates/server/tests/plugins.rs` |
