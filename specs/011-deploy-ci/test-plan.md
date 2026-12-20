# Test plan: Deployment, CI, supply chain and observability

> Written after the implementation, to close the SD-03 artifact gap. It is not backdated and does not claim the feature was planned this way before coding.
> Master spec revision: sha256 65e3b1f30f2f. Current status and evidence live in
> `docs/specifications/traceability.yaml` (`python scripts/spec/check.py --rtm md`).

## Strategy

- CI (`.github/workflows/ci.yml`): fmt/clippy/tests, e2e, benchmark, SDD gate, Compose config, Helm lint and NetworkPolicy assertion, image builds, contract gate, supply-chain job (cargo-deny, cargo-audit, pip-audit, npm audit, gitleaks, SBOMs, image scan), CL-T-30 conformance of the CLI, REST, both SDKs and MCP (`scripts/conformance.py`), web unit and Playwright/axe tests with the keyboard walkthrough against the real server, workflow and shell lint, coverage job, docs smoke, portable smoke on macOS arm64 and Windows, `promtool check rules` on the alert rules.
- Release workflow (`.github/workflows/release.yml`) is a dry run until the maintainer enables it: it signs with a throwaway key, pushes to a registry inside the job and verifies the result; `scripts/release/verify.sh` is tested against a locally signed sample and a tampered one (`scripts/release/test-verify.sh`).
- Nightly (`.github/workflows/nightly.yml`): live identity provider, Helm install/upgrade/uninstall on kind with one verification job, S3 store, restore drill, coverage.
- Negative cases: a GPL crate or vulnerable version fails cargo-deny; a skipped mandatory test fails CI; a tampered artifact fails verify.sh.

## Requirements and their acceptance tests

| Requirement | Kind | Acceptance tests (spec §19) | Where the tests live |
|---|---|---|---|
| CL-FR-36 | acceptance | CL-T-32 | `crates/server/tests/api.rs`; `.github/workflows/ci.yml`; `deploy/ci/gitlab-ci.yml`; `scripts/e2e.sh` |
| CL-FR-38 | acceptance | CL-T-33 | `crates/server/tests/api.rs`; `deploy/helm/contractlens`; `scripts/backup.sh` |
| CL-NFR-18 | gate / measurement | — | `crates/verify/tests/verify.rs`; `crates/core/tests/coverage_*.rs`; `crates/verify/tests/coverage_*.rs`; `crates/compile/tests/coverage_*.rs`; `scripts/ops/coverage.sh`; `scripts/ops/coverage-policy.json` |
| CL-NFR-20 | gate / measurement | — | `crates/compile/tests/artifacts.rs`; `SECURITY.md`; `deny.toml`; `.github/scripts/test-deny-policy.sh`; `scripts/ops/sbom.sh` |
| CL-NFR-21 | gate / measurement | — | `scripts/backup.sh` |
| CL-NFR-22 | gate / measurement | — | `README.md`; `docs/proof-scope.md`; `docs/compatibility.md`; `docs/guides/install.md`; `docs/guides/upgrade.md`; `scripts/docs-smoke.sh` |
| CL-T-32 | acceptance test | validates CL-FR-36 | `crates/server/tests/api.rs`; `scripts/e2e.sh` |
| CL-T-34 | acceptance test | validates CL-FR-39 | `deploy/compose/docker-compose.yml`; `README.md` |

Acceptance tests owned by another feature folder but required here: CL-T-33 (specs/006-server-api).

## Contracts

- Helm values (`deploy/helm/contractlens/values.yaml`)
- Compose (`deploy/compose/docker-compose.yml`)
- CI gate templates (`deploy/ci/gitlab-ci.yml`)
- Metric names and alert topics (`deploy/observability/`)
