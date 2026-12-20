# Security

## Reporting a vulnerability

Report privately to the maintainers instead of opening a public issue. Include the affected
component, the version or commit, and a reproduction.

## Threat model

ContractLens treats every input as untrusted: schemas, mapping specs, plugin modules, compiled
artifacts, bundles, webhook payloads, AI provider output and solver output.

| Asset | Threat | Entry | Mitigation | Verification | Residual risk |
|---|---|---|---|---|---|
| Host machine | Code execution from a mapping | DSL text | Declarative grammar without eval, shell or network ops; node and size limits | `rejects_shell_op_with_span`, `enforces_node_limit` | None known |
| Host machine | Guest escape from an adapter | WASM artifact | wasmi interpreter, import-free modules only, fuel and memory caps | `sandbox_limits_and_blob_checks` | Bugs in wasmi |
| Host machine | Malicious plugin | Plugin module | Digest pinned in the project file, import-free, same sandbox, host re-validates output | `avro_plugin_is_sandboxed_and_pinned` | A pinned plugin can still return wrong types; they are reviewed and proofs over opaque parts are UNKNOWN |
| Host machine | Resource exhaustion | Schemas, solver | 10 MiB / 1000 nodes / ref depth 32; solver time and memory caps; job quotas | `limits_are_enforced`, `idempotency_pagination_and_cancel` | Large legitimate inputs need raised limits |
| Project data | Cross-project access (IDOR) | REST, MCP | Every object is scoped to its project; non-members get 404 | `team_mode_auth_roles_and_isolation`, `test_resource_rejects_cross_project` | None known |
| Approvals | Self-approval, forged approval | REST | Separation of duties, Approve permission, audit trail, revocation | `lifecycle_verify_compile_bundle` | Owners can enable `allowSelfApproval` |
| Proof results | False PROVED | Solver output | Witness replay, UNKNOWN on undecodable models, benchmark gate with zero false PROVED | `bench/results`, `encoder_conforms_to_interpreter_exhaustively` | Encoder bugs outside tested cases |
| Bundles | Tampering | Bundle files | Ed25519 signatures over the manifest, digests per file, trusted keys only | `bundles_are_signed_and_tamper_evident` | Key management is the operator's |
| Webhooks | Replay, forgery, cross-project injection | `/v1/webhooks/*`, `/v1/projects/{id}/webhooks` | HMAC-SHA256, ±300 s window, delivery id dedup; signature format and timestamp checked before any database access, binding secrets read only for the repository named in the payload; per-project bindings whose secrets live in `webhookSecretsDir/<projectId>/` (a project cannot reference another project's secret); bound deliveries are recorded in the bound project only | `personal_mode_refuses_non_loopback_and_webhooks_are_signed`, `webhooks_are_scoped_to_the_bound_project`, `only_managers_bind_webhooks` | Secret rotation is manual; the instance-wide secret stays valid for every repository (events recorded instance-wide) |
| Webhooks (GitLab token) | Replay, forgery | `/v1/webhooks/gitlab` with `X-Gitlab-Token` | Only bindings created with `auth: gitlab-token` (provider gitlab) accept it; constant-time comparison with that binding's secret; `X-Gitlab-Event-UUID` required and recorded once, and each body digest accepted once; HMAC bindings and the instance secret never accept a token | `gitlab_token_webhooks_route_once_and_never_satisfy_hmac_bindings` | Weaker than HMAC: the token is a static shared secret, not bound to the body or a time, and is sent with every delivery. Anyone who sees one delivery (TLS termination, proxy logs) can send new, different payloads for that repository. Use it only over TLS, rotate the token after any exposure, and prefer an HMAC-signing relay where possible |
| Personal data | Leak to an AI provider | Suggestions, repair candidates | Provider off by default; per-project consent `off`/`local`/`external`, checked against the worker's reported provider locality (unknown counts as external) and the worker's own `CONTRACTLENS_AI_ALLOW_EXTERNAL` opt-in; redaction in the API (Rust) and again in the worker (Python), both held to one canary fixture: PII fields reduced to type kind, defaults, examples, descriptions and regex patterns dropped, secrets and e-mails masked; witnesses reach the worker as their shape only; provider key read from a file; per-project daily call budget; every attempt, denial and failure audited with byte counts, never content | `model_requests_carry_no_canaries_and_offer_the_deterministic_candidates`, `consent_and_locality_gate_every_model_call`, `redaction_matches_the_shared_canary_fixture` (Rust and Python), `test_the_prompt_carries_no_canaries_and_the_key_comes_from_the_file`, `test_an_external_provider_needs_the_operator_opt_in_and_project_consent`, `model_repairs_are_checked_dry_run_and_never_stored` | Field names and enum labels are sent by design; masking is pattern-based and cannot recognise every personal datum in a name or label |
| Mapping contract | AI output and prompt injection (a schema text or a provider steers the model to weaken or bypass the contract) | Suggestions, repair candidates | Model output is data: candidates may cite only evidence the request offered, each is type-checked on its own against the pinned schema revisions, the draft is rendered by the API from selected candidates and never stored; a draft for another source or target is reported (`SUGGESTION_SCOPE_MISMATCH`); loss, equivalence, domain, complement and mode changes are flagged `weakensContract` and never applied; exact deterministic candidates cannot be displaced; provider failures map to one fixed 502 without echoing provider content; approval still needs a type-correct revision, review and verification | `model_candidates_that_fail_the_type_check_are_rejected_and_never_approvable`, `a_draft_for_another_scope_is_reported_and_weakening_is_flagged`, `model_evidence_must_come_from_the_request_and_exact_matches_stay_first`, `provider_failures_are_a_fixed_502_and_still_audited`, `test_model_output_is_screened`, `test_provider_failures_are_one_opaque_502` | A type-correct but semantically wrong candidate can still be selected into the draft; review and verification are the defence |
| Personal data | Complement retention | Lens mode | Complement disabled by default; PII fields need explicit approval | `complement_is_denied_by_default_and_pii_needs_approval` | Expired data stays in backups until they rotate out |
| Credentials | Token theft | API | Tokens stored as SHA-256 hashes; personal mode binds to loopback only; OIDC via pinned JWKS | `personal_mode_refuses_non_loopback_and_webhooks_are_signed` | OIDC not tested against a live IdP |

## Deployment hardening

- Personal mode refuses non-loopback binds. Team mode requires tokens or OIDC.
- The Helm chart isolates verification workers with a NetworkPolicy: no ingress, egress only to
  PostgreSQL and DNS. Add your own policies for the other components.
- All images run as non-root users. Do not mount the Docker socket into workers.
- Keep the bundle signing key and webhook secret outside the image (`*_FILE` settings).
- Team mode refuses plain HTTP on a non-loopback address unless TLS is configured or a
  TLS-terminating proxy is declared; the Helm chart refuses an ingress without TLS.
- Secret rotation, access revocation and incident steps: [runbook](docs/operations/runbook.md).

## Known gaps

SBOM generation, license scanning and dependency audit are not yet part of CI (CL-NFR-20). See
`python scripts/spec/check.py --report` for the full list.
