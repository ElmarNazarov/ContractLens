# Tasks: Obligations, SMT encoding, witnesses and repairs

| Task | Requirement | Verification |
|---|---|---|
| Implement and test CL-FR-18 | CL-FR-18 | `examples/status-collision`; `bench/cases/C1-approved-equiv-3`; `bench/cases/C2-wrong-equiv-3` |
| Implement and test CL-FR-19 | CL-FR-19 | `crates/verify/tests/verify.rs::encoder_conforms_to_interpreter_exhaustively`; `crates/verify/tests/language.rs::unions_lookup_and_nullable_items_conform_to_the_interpreter`; `crates/verify/tests/language.rs::union_handoff_conforms`; `crates/verify/tests/language.rs::nested_mixed_scales_keep_their_overflow_check` |
| Implement and test CL-FR-20 | CL-FR-20 | `crates/verify/tests/verify.rs::empty_domain_is_reported`; `bench/cases/E2-empty-domain-0` |
| Implement and test CL-FR-21 | CL-FR-21 | `crates/verify/tests/verify.rs::status_collision_is_a_validated_counterexample`; `crates/verify/tests/verify.rs::bijective_round_trips_are_proved`; `bench/results/results.json`; `crates/verify/tests/language.rs::correct_union_mappings_are_proved`; `crates/verify/tests/language.rs::information_lost_in_one_case_is_a_validated_counterexample`; `crates/verify/tests/language.rs::what_the_encoding_does_not_model_is_unknown` |
| Implement and test CL-FR-22 | CL-FR-22 | `crates/verify/tests/verify.rs::status_collision_is_a_validated_counterexample`; `crates/verify/src/solver.rs::parses_answers` |
| Implement and test CL-FR-23 | CL-FR-23 | `crates/verify/tests/verify.rs::unsupported_operations_are_unknown_with_empirical_results`; `bench/cases/E1-concat-0` |
| Implement and test CL-FR-25 | CL-FR-25 | `crates/verify/tests/verify.rs::multi_hop_composition`; `examples/multi-hop`; `bench/cases/D2-chain-loss-0` |
| Implement and test CL-FR-27 | CL-FR-27 | `crates/verify/tests/verify.rs::repairs_are_explicit_and_never_applied`; `crates/server/tests/api.rs::lifecycle_verify_compile_bundle`; `crates/core/tests/language.rs::new_or_looser_joins_are_contract_weakenings` |
| Implement and test CL-NFR-01 | CL-NFR-01 | `crates/verify/src/obligations.rs`; `crates/verify/tests/verify.rs::unsupported_operations_are_unknown_with_empirical_results` |
| Implement and test CL-NFR-03 | CL-NFR-03 | `crates/verify/src/obligations.rs`; `bench/cases/B5-first-item-3` |
| Implement and test CL-T-14 | CL-T-14 | `examples/serial-cardinality`; `bench/cases/B5-first-item-3` |
| Implement and test CL-T-15 | CL-T-15 | `crates/verify/tests/verify.rs::bijective_round_trips_are_proved`; `bench/cases/A2-enum-perm-3` |
| Implement and test CL-T-16 | CL-T-16 | `crates/verify/tests/verify.rs::status_collision_is_a_validated_counterexample`; `crates/core/tests/semantics.rs::non_injective_enum_has_no_synthesized_inverse` |
| Implement and test CL-T-18 | CL-T-18 | `bench/cases/C1-approved-equiv-3`; `bench/cases/C2-wrong-equiv-3` |
| Implement and test CL-T-19 | CL-T-19 | `crates/verify/tests/verify.rs::encoder_conforms_to_interpreter_exhaustively`; `crates/verify/tests/language.rs::unions_lookup_and_nullable_items_conform_to_the_interpreter` |
| Implement and test CL-T-20 | CL-T-20 | `crates/verify/tests/verify.rs::empty_domain_is_reported`; `crates/verify/tests/verify.rs::unsupported_operations_are_unknown_with_empirical_results`; `crates/verify/tests/language.rs::what_the_encoding_does_not_model_is_unknown` |
| Implement and test CL-T-21 | CL-T-21 | `crates/verify/tests/verify.rs::status_collision_is_a_validated_counterexample`; `crates/verify/src/solver.rs::parses_answers` |
| Implement and test CL-T-22 | CL-T-22 | `crates/verify/tests/verify.rs::unsupported_operations_are_unknown_with_empirical_results` |
| Implement and test CL-T-24 | CL-T-24 | `crates/verify/tests/verify.rs::multi_hop_composition`; `bench/cases/D2-chain-loss-0` |
| Implement and test CL-T-26 | CL-T-26 | `crates/verify/tests/verify.rs::repairs_are_explicit_and_never_applied` |
