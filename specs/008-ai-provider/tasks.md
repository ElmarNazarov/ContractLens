# Tasks: AI mapping suggestions

| Task | Requirement | Verification |
|---|---|---|
| Implement and test CL-FR-09 | CL-FR-09 | `services/ai-worker/tests/test_worker.py::test_off_by_default`; `services/ai-worker/tests/test_worker.py::test_heuristic_draft_is_reviewable`; `services/ai-worker/tests/test_worker.py::test_draft_screening_rejects_foreign_ops` |
| Implement and test CL-FR-34 | CL-FR-34 | `services/ai-worker/tests/test_worker.py::test_off_by_default`; `services/ai-worker/tests/test_worker.py::test_redaction_drops_pii_defaults_and_secrets` |
| Implement and test CL-NFR-14 | CL-NFR-14 | `services/ai-worker/tests/test_worker.py::test_redaction_drops_pii_defaults_and_secrets`; `crates/core/tests/semantics.rs::complement_is_denied_by_default_and_pii_needs_approval` |
| Implement and test CL-T-08 | CL-T-08 | `services/ai-worker/tests/test_worker.py::test_heuristic_draft_is_reviewable` |
