# Tasks: REST API v1, jobs and governance

| Task | Requirement | Verification |
|---|---|---|
| Implement and test CL-FR-01 | CL-FR-01 | `crates/server/tests/api.rs::team_mode_auth_roles_and_isolation`; `integrations/mcp/tests/test_tools.py::test_resource_rejects_cross_project`; `crates/server/tests/isolation.rs::cross_project_objects_and_downloads_are_404_and_member_removal_revokes_access`; `crates/server/tests/governance.rs::policy_changes_are_versioned_hashed_and_audited`; `crates/server/tests/governance.rs::project_settings_map_legacy_consent_and_guard_self_approval` |
| Implement and test CL-FR-10 | CL-FR-10 | `crates/server/tests/api.rs::lifecycle_verify_compile_bundle`; `crates/server/tests/governance.rs::expired_approval_request_cannot_authorize_a_compile`; `crates/server/tests/governance.rs::approval_request_bound_to_a_digest_is_rejected_for_another_target`; `crates/server/tests/governance.rs::changing_mode_requires_reverification` |
| Implement and test CL-FR-37 | CL-FR-37 | `crates/core/tests/semantics.rs::complement_is_denied_by_default_and_pii_needs_approval`; `services/ai-worker/tests/test_worker.py::test_redaction_drops_pii_defaults_and_secrets`; `crates/server/tests/api.rs::lifecycle_verify_compile_bundle`; `crates/server/tests/provenance.rs::audit_export_streams_every_event_and_records_downloads_revisions_jobs_and_drift`; `crates/server/tests/retention.rs::evidence_expires_and_a_purged_proof_never_opens_the_gate`; `crates/server/tests/retention.rs::a_legal_hold_keeps_everything_and_blocks_deletion`; `crates/server/tests/retention.rs::deleting_a_schema_cascades_only_when_asked`; `crates/server/tests/retention.rs::retention_periods_are_one_versioned_part_of_the_project_policy`; `crates/server/tests/retention.rs::expiry_and_deletion_give_storage_quota_back_and_take_reviewed_semantics_along` |
| Implement and test CL-NFR-15 | CL-NFR-15 | `crates/server/src/api.rs` |
| Implement and test CL-NFR-16 | CL-NFR-16 | `crates/server/src/worker.rs`; `crates/server/tests/api.rs::idempotency_pagination_and_cancel`; `crates/server/tests/outbox.rs::each_job_event_reaches_a_deduplicating_sink_once_across_restarts`; `crates/server/tests/migrations.rs::a_failed_event_write_rolls_back_the_state_change` |
| Implement and test CL-NFR-17 | CL-NFR-17 | `crates/server/tests/api.rs::lifecycle_verify_compile_bundle`; `bench/cases/D3-drift-source-range-widened`; `crates/server/tests/provenance.rs::breaking_drift_marks_existing_artifacts_and_bundles_stale`; `crates/server/tests/provenance.rs::annotation_review_marks_dependent_proofs_stale` |
| Implement and test CL-T-01 | CL-T-01 | `crates/server/tests/api.rs::team_mode_auth_roles_and_isolation`; `crates/server/tests/api.rs::lifecycle_verify_compile_bundle`; `crates/server/tests/isolation.rs::cross_project_objects_and_downloads_are_404_and_member_removal_revokes_access`; `crates/server/tests/isolation.rs::job_event_streams_end_when_access_is_revoked` |
| Implement and test CL-T-09 | CL-T-09 | `crates/server/tests/api.rs::lifecycle_verify_compile_bundle`; `crates/server/tests/governance.rs::changing_mode_requires_reverification`; `crates/server/tests/governance.rs::weakening_revisions_need_a_domain_reviewer_who_is_not_the_author` |
| Implement and test CL-T-33 | CL-T-33 | `crates/server/tests/api.rs::idempotency_pagination_and_cancel`; `crates/server/tests/api.rs::team_mode_auth_roles_and_isolation`; `crates/server/tests/isolation.rs::cross_project_objects_and_downloads_are_404_and_member_removal_revokes_access`; `crates/server/tests/hooks_lists.rs::project_lists_are_paged_filtered_and_isolated`; `crates/server/tests/retention.rs::evidence_expires_and_a_purged_proof_never_opens_the_gate`; `crates/server/tests/retention.rs::a_legal_hold_keeps_everything_and_blocks_deletion`; `crates/server/tests/retention.rs::deleting_a_schema_cascades_only_when_asked` |
| Implement and test SD-04 | SD-04 | `scripts/gen-openapi.py`; `schemas/openapi.json`; `scripts/spec/contract_compat.py`; `scripts/spec/test_contract_compat.py` |

Evidence for requirements traced to other feature folders (listed here for
reference):

| Requirement | Verification |
|---|---|
| CL-FR-02, CL-T-02 | `crates/server/tests/provenance.rs::approved_refs_resolve_remote_refs_and_are_recorded_with_provenance` |
| CL-FR-26, CL-T-25 | `crates/server/tests/provenance.rs::breaking_drift_marks_existing_artifacts_and_bundles_stale` |
| CL-FR-27, CL-T-26 | `crates/core/src/weakening.rs`; `crates/server/tests/governance.rs::weakening_revisions_need_a_domain_reviewer_who_is_not_the_author`; `crates/server/tests/governance.rs::loss_acceptance_request_authorizes_a_weakening_approval` |
| CL-FR-31, CL-T-30 | `crates/server/tests/provenance.rs::annotation_sets_apply_only_when_approved_and_match_the_cli`; `crates/server/tests/provenance.rs::plugin_formats_without_a_pinned_plugin_are_unsupported` |
| CL-FR-34 | `crates/server/tests/governance.rs::withdrawing_ai_consent_blocks_model_suggestions` |
| CL-FR-36 | `crates/server/tests/hooks_lists.rs::gitlab_token_webhooks_route_once_and_never_satisfy_hmac_bindings` |
