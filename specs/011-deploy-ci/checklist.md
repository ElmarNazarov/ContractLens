# Review checklist: Deployment, CI, supply chain and observability

> Written after the implementation, to close the SD-03 artifact gap. It is not backdated and does not claim the feature was planned this way before coding.
> Master spec revision: sha256 65e3b1f30f2f. Current status and evidence live in
> `docs/specifications/traceability.yaml` (`python scripts/spec/check.py --rtm md`).

Ticked items were checked against the repository on the date above; open items name the RTM entry that
tracks them. Ticking an item is not acceptance (constitution §9).

## Consistency

- [x] Every requirement listed in `spec.md` is assigned to this folder in the RTM (`check.py`).
- [x] Every requirement has a task row in `tasks.md` and a row in `test-plan.md` (`check.py`).
- [x] FR entries list the acceptance tests of spec §19 (`check.py`).
- [ ] No known conflict between the Master spec and the implementation (see `analyze.md`).

## Privacy and security

- [x] Metrics use bounded labels only (kind, state, status, target, outcome); never project, mapping, field or job IDs, schema text or sample values.
- [x] PR workflows run without publish secrets; the release workflow is gated by a protected environment.
- [x] Threats for this area are listed in `docs/threat-model.md` with a verification test ID or an explicit residual risk.

## Completeness

- [x] Positive, negative, missing-information and denial cases are named in `test-plan.md`.
- [ ] CL-FR-36 is implemented: Webhooks are bound per project with per-project secret directories and enqueue drift jobs (tested on the default store); the PostgreSQL delivery-idempotency path has no automated test without a database (CONTRACTLENS_TEST_DATABASE_URL), and webhook secret rotation is a manual operator step.
- [ ] CL-FR-38 is implemented: OIDC (pinned JWKS) has no automated test against a real IdP; S3-compatible CAS is not implemented (CAS is a filesystem volume); restore was not timed.
- [ ] CL-NFR-18 is implemented: Property and differential tests exist; branch coverage is not measured in CI yet. Update: scripts/ops/coverage.sh (cargo-llvm-cov 0.9.4 --branch, nightly-2026-12-01) measured branch coverage in a local container: grammar 70.8%, types 65.7%, encoding 68.2%, authority 85.7%, security 68.4%, Python auth/redaction 75.0% against the 85% target. Only authority meets it and is enforced by the CI coverage job; the job has not run in CI yet, so this stays unmeasured.
- [ ] CL-NFR-20 is implemented: No SBOM, license scan or dependency audit step in CI yet. Update: the CI supply-chain job now runs cargo deny (deny.toml, with negative controls), cargo audit, pip-audit, npm audit, gitleaks over the full history and SBOM generation, and the deploy job scans the images with trivy and writes image SBOMs. A local run found no advisory, license or source violation (cargo deny), no vulnerable crate among 250 (cargo audit) and no known vulnerability in the locked Python and npm sets. Open: trivy finds fixable HIGH/CRITICAL advisories in the base-image pip and npm copies of the MCP, AI-worker (5 each) and web (35) images; deep YAML nesting aborts the CLI and server (stack overflow), reproduced with a 20 KB schema. None of these jobs has run in CI yet.
- [ ] CL-NFR-21 is implemented: Backup and restore scripts exist; RPO/RTO were not measured.
- [ ] CL-NFR-22 is implemented: docs/compatibility.md, docs/guides/install.md, docs/guides/upgrade.md and docs/reference/cli.md (generated from --help and diffed by the docs-smoke CI job) were added after this entry was marked covered. macOS 14 and Windows Server 2025 are smoke level only (scripts/smoke-portable.*), and that CI job has not run yet; no independent clean install has been done.
- [ ] CL-T-34 is implemented: Independent clean install and release signatures are owner steps.

## Measurability

- [ ] CL-NFR-18 has a reproducible test or measurement artifact (Property and differential tests exist; branch coverage is not measured in CI yet. Update: scripts/ops/coverage.sh (cargo-llvm-cov 0.9.4 --branch, nightly-2026-12-01) measured branch coverage in a local container: grammar 70.8%, types 65.7%, encoding 68.2%, authority 85.7%, security 68.4%, Python auth/redaction 75.0% against the 85% target. Only authority meets it and is enforced by the CI coverage job; the job has not run in CI yet, so this stays unmeasured.)
- [ ] CL-NFR-20 has a reproducible test or measurement artifact (No SBOM, license scan or dependency audit step in CI yet. Update: the CI supply-chain job now runs cargo deny (deny.toml, with negative controls), cargo audit, pip-audit, npm audit, gitleaks over the full history and SBOM generation, and the deploy job scans the images with trivy and writes image SBOMs. A local run found no advisory, license or source violation (cargo deny), no vulnerable crate among 250 (cargo audit) and no known vulnerability in the locked Python and npm sets. Open: trivy finds fixable HIGH/CRITICAL advisories in the base-image pip and npm copies of the MCP, AI-worker (5 each) and web (35) images; deep YAML nesting aborts the CLI and server (stack overflow), reproduced with a 20 KB schema. None of these jobs has run in CI yet.)
- [ ] CL-NFR-21 has a reproducible test or measurement artifact (Backup and restore scripts exist; RPO/RTO were not measured.)
- [ ] CL-NFR-22 has a reproducible test or measurement artifact (docs/compatibility.md, docs/guides/install.md, docs/guides/upgrade.md and docs/reference/cli.md (generated from --help and diffed by the docs-smoke CI job) were added after this entry was marked covered. macOS 14 and Windows Server 2025 are smoke level only (scripts/smoke-portable.*), and that CI job has not run yet; no independent clean install has been done.)
