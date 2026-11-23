# Tasks: Schema-import plugins

| Task | Requirement | Verification |
|---|---|---|
| Implement and test CL-FR-35 | CL-FR-35 | `crates/cli/tests/plugin.rs::avro_plugin_is_sandboxed_and_pinned`; `plugins/avro` |
| Implement and test CL-T-31 | CL-T-31 | `services/ai-worker/tests/test_worker.py::test_off_by_default`; `crates/cli/tests/plugin.rs::avro_plugin_is_sandboxed_and_pinned` |
