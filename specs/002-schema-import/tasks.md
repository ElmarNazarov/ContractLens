# Tasks: Schema import and drift

| Task | Requirement | Verification |
|---|---|---|
| Implement and test CL-FR-02 | CL-FR-02 | `crates/import/tests/importers.rs::json_schema_import_keeps_unknowns_and_denies_remote_refs`; `crates/import/tests/importers.rs::approved_remote_ref_is_pinned_by_digest`; `crates/server/tests/api.rs::lifecycle_verify_compile_bundle` |
| Implement and test CL-FR-03 | CL-FR-03 | `crates/import/tests/importers.rs::json_schema_import_keeps_unknowns_and_denies_remote_refs`; `crates/import/tests/importers.rs::openapi_30_nullable_and_components`; `crates/import/tests/unions.rs::a_one_of_with_distinct_constant_tags_is_a_tagged_union`; `crates/import/tests/unions.rs::ambiguous_unions_stay_opaque_with_a_diagnostic`; `crates/import/tests/unions.rs::an_openapi_discriminator_names_the_tag`; `crates/import/tests/unions.rs::patterns_keep_their_search_meaning_or_are_retained` |
| Implement and test CL-FR-04 | CL-FR-04 | `crates/import/tests/importers.rs::graphql_lists_nullability_and_recursion`; `crates/import/tests/unions.rs::a_graphql_union_of_objects_is_tagged_by_typename` |
| Implement and test CL-FR-05 | CL-FR-05 | `crates/import/tests/importers.rs::ddl_constraints_without_execution` |
| Implement and test CL-FR-06 | CL-FR-06 | `crates/import/tests/importers.rs::odata_and_csv_profiles`; `examples/odata-mock` |
| Implement and test CL-FR-26 | CL-FR-26 | `crates/import/tests/importers.rs::drift_detects_enum_and_scale_changes`; `bench/cases/D3-drift-source-enum-widened`; `crates/server/tests/api.rs::lifecycle_verify_compile_bundle`; `crates/import/tests/unions.rs::drift_reports_changes_of_union_cases_at_the_union` |
| Implement and test CL-NFR-02 | CL-NFR-02 | `crates/import/tests/importers.rs::limits_are_enforced` |
| Implement and test CL-T-02 | CL-T-02 | `crates/import/tests/importers.rs::json_schema_import_keeps_unknowns_and_denies_remote_refs`; `crates/import/tests/importers.rs::approved_remote_ref_is_pinned_by_digest` |
| Implement and test CL-T-03 | CL-T-03 | `crates/import/tests/importers.rs::openapi_30_nullable_and_components` |
| Implement and test CL-T-04 | CL-T-04 | `crates/import/tests/importers.rs::graphql_lists_nullability_and_recursion`; `crates/import/tests/unions.rs::a_graphql_union_of_objects_is_tagged_by_typename` |
| Implement and test CL-T-05 | CL-T-05 | `crates/import/tests/importers.rs::ddl_constraints_without_execution` |
| Implement and test CL-T-06 | CL-T-06 | `crates/import/tests/importers.rs::odata_and_csv_profiles` |
| Implement and test CL-T-25 | CL-T-25 | `crates/import/tests/importers.rs::drift_detects_enum_and_scale_changes`; `crates/server/tests/api.rs::lifecycle_verify_compile_bundle` |
