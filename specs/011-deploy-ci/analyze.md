# Analyze: Deployment, CI, supply chain and observability

> Written after the implementation, to close the SD-03 artifact gap. It is not backdated and does not claim the feature was planned this way before coding.
> Master spec revision: sha256 65e3b1f30f2f. Current status and evidence live in
> `docs/specifications/traceability.yaml` (`python scripts/spec/check.py --rtm md`).

## Orphan and duplicate IDs

None: `python scripts/spec/check.py` fails on orphan RTM entries, unmapped requirements, duplicate IDs in the
defining tables of the Master spec and IDs listed in the wrong feature folder.

## Requirements in scope

CL-FR-36, CL-FR-38, CL-NFR-18, CL-NFR-20, CL-NFR-21, CL-NFR-22, CL-T-32, CL-T-34

## Conflicts between the Master spec and the implementation

- Spec §6 names pnpm; web/ and sdk/typescript use npm lockfiles (an ADR is owned by the web stream).
- Spec §2 names macOS arm64 and Windows toolchain smoke; they are smoke-only, never 'certified', in docs/compatibility.md.

## Open assumptions

- Branch coverage needs a nightly compiler (`cargo llvm-cov --branch`); the nightly is pinned next to the stable toolchain.
- RPO/RTO (CL-NFR-21) need a timed restore drill on the reference profile.

## Unresolved items carried by the RTM

- CL-FR-36 (implemented): Webhooks are bound per project with per-project secret directories and enqueue drift jobs (tested on the default store); the PostgreSQL delivery-idempotency path has no automated test without a database (CONTRACTLENS_TEST_DATABASE_URL), and webhook secret rotation is a manual operator step.
- CL-FR-38 (implemented): OIDC (pinned JWKS) has no automated test against a real IdP; S3-compatible CAS is not implemented (CAS is a filesystem volume); restore was not timed.
- CL-NFR-18 (implemented): Property and differential tests exist; branch coverage is not measured in CI yet. Update: scripts/ops/coverage.sh (cargo-llvm-cov 0.9.4 --branch, nightly-2026-12-01) measured branch coverage in a local container: grammar 70.8%, types 65.7%, encoding 68.2%, authority 85.7%, security 68.4%, Python auth/redaction 75.0% against the 85% target. Only authority meets it and is enforced by the CI coverage job; the job has not run in CI yet, so this stays unmeasured.
- CL-NFR-20 (implemented): No SBOM, license scan or dependency audit step in CI yet. Update: the CI supply-chain job now runs cargo deny (deny.toml, with negative controls), cargo audit, pip-audit, npm audit, gitleaks over the full history and SBOM generation, and the deploy job scans the images with trivy and writes image SBOMs. A local run found no advisory, license or source violation (cargo deny), no vulnerable crate among 250 (cargo audit) and no known vulnerability in the locked Python and npm sets. Open: trivy finds fixable HIGH/CRITICAL advisories in the base-image pip and npm copies of the MCP, AI-worker (5 each) and web (35) images; deep YAML nesting aborts the CLI and server (stack overflow), reproduced with a 20 KB schema. None of these jobs has run in CI yet.
- CL-NFR-21 (implemented): Backup and restore scripts exist; RPO/RTO were not measured.
- CL-NFR-22 (implemented): docs/compatibility.md, docs/guides/install.md, docs/guides/upgrade.md and docs/reference/cli.md (generated from --help and diffed by the docs-smoke CI job) were added after this entry was marked covered. macOS 14 and Windows Server 2025 are smoke level only (scripts/smoke-portable.*), and that CI job has not run yet; no independent clean install has been done.
- CL-T-34 (implemented): Independent clean install and release signatures are owner steps.

Gaps are tracked as tasks, never deleted from the spec (spec §16.3 Converge).
