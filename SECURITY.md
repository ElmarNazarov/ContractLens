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
| Personal data | Leak to an AI provider | Suggestions | Provider off by default; PII fields reduced to type kind, secrets and e-mails masked | `test_redaction_drops_pii_defaults_and_secrets` | Free-text descriptions are user content |
| Personal data | Complement retention | Lens mode | Complement disabled by default; PII fields need explicit approval | `complement_is_denied_by_default_and_pii_needs_approval` | Retention expiry is not automated yet |
| Credentials | Token theft | API | Tokens stored as SHA-256 hashes; personal mode binds to loopback only; OIDC via pinned JWKS | `personal_mode_refuses_non_loopback_and_webhooks_are_signed` | OIDC not tested against a live IdP |

## Deployment hardening

- Personal mode refuses non-loopback binds. Team mode requires tokens or OIDC.
- The Helm chart isolates verification workers with a NetworkPolicy: no ingress, egress only to
  PostgreSQL and DNS. Add your own policies for the other components.
- All images run as non-root users. Do not mount the Docker socket into workers.
- Keep the bundle signing key and webhook secret outside the image (`*_FILE` settings).

## Known gaps

SBOM generation, license scanning and dependency audit are not yet part of CI (CL-NFR-20). See
`python scripts/spec/check.py --report` for the full list.
