# Tasks: Deployment and CI

| Task | Requirement | Verification |
|---|---|---|
| Implement and test CL-FR-36 | CL-FR-36 | `crates/server/tests/api.rs::personal_mode_refuses_non_loopback_and_webhooks_are_signed`; `.github/workflows/ci.yml`; `deploy/ci/gitlab-ci.yml` |
| Implement and test CL-FR-38 | CL-FR-38 | `crates/server/tests/api.rs::team_mode_auth_roles_and_isolation`; `crates/server/tests/api.rs::idempotency_pagination_and_cancel`; `crates/server/tests/api.rs::postgres_backend_lifecycle`; `deploy/helm/contractlens`; `scripts/backup.sh` |
| Implement and test CL-NFR-18 | CL-NFR-18 | `crates/verify/tests/verify.rs::encoder_conforms_to_interpreter_exhaustively` |
| Implement and test CL-NFR-20 | CL-NFR-20 | `crates/compile/tests/artifacts.rs::bundles_are_signed_and_tamper_evident`; `SECURITY.md` |
| Implement and test CL-NFR-21 | CL-NFR-21 | `scripts/backup.sh` |
| Implement and test CL-NFR-22 | CL-NFR-22 | `README.md`; `docs/proof-scope.md` |
| Implement and test CL-T-32 | CL-T-32 | `crates/server/tests/api.rs::personal_mode_refuses_non_loopback_and_webhooks_are_signed` |
| Implement and test CL-T-34 | CL-T-34 | `deploy/compose/docker-compose.yml`; `README.md` |
