# Plan: Deployment and CI

- `deploy/docker`, `deploy/compose`, `deploy/helm/contractlens`, `.github/workflows/ci.yml`, `deploy/ci/gitlab-ci.yml`, `scripts/backup.sh`
- `deploy/observability` (Prometheus rules, promtool tests, Grafana dashboard, metric contract check)
- `.github/workflows/release.yml` (dry run until the maintainer enables it), `scripts/release/verify.sh`
- Supply chain: `deny.toml`, `.github/scripts/test-deny-policy.sh`, `scripts/ops/sbom.sh`, gitleaks,
  trivy and syft in CI. Pins: `rust-toolchain.toml`, `uv.lock`, action SHAs, image digests,
  `.github/dependabot.yml`
- Coverage: `scripts/ops/coverage.sh`, `scripts/ops/coverage-policy.json`, CI job `coverage`
- Smoke: `scripts/smoke-portable.{sh,ps1}` (macOS, Windows), `scripts/docs-smoke.sh` (docs, Compose)

## State model

<!-- State and threat model added after the implementation (spec §16.3); it describes the current implementation. -->

- Release: `tag pushed -> build (dry run) -> images and SBOMs -> publish`. The publish step runs only
  when `CONTRACTLENS_RELEASE_ENABLED` is `true` and the protected `release` environment approves. It
  then attests, signs `SHA256SUMS` keylessly and creates a draft. A maintainer publishes the draft;
  nothing is published automatically.
- Contract gate in CI: `verified -> gate passes`; `violation (3) | inconclusive or stale (4) -> gate
  fails`. The gate never edits thresholds.
- Backups: `scripts/backup.sh` writes a dump, the CAS archive and their checksums. Restore stops the
  API and worker, replaces both, then starts them. The backup timestamp metric drives the backup alerts.
- Coverage policy: a group moves from reported to enforced only once it meets 85%. It never moves back,
  and the target is never lowered.

## Threat model

Rows in [`docs/threat-model.md`](../../docs/threat-model.md): supply-chain, untrusted input: repo,
credential leakage, denial of service. The attacker is a pull request author, or a compromised
dependency, action or image. Controls: `permissions: contents: read`, no secrets in PR workflows,
actions pinned by SHA and images by digest, lockfiles, `cargo deny`/`cargo audit`/`pip-audit`/`npm
audit`/gitleaks/trivy, and keyless signing with provenance only in the protected release job.
Residual risk: base images in `deploy/docker` are not digest-pinned yet; branch protection, the
release environment, the signing identity and the registry are owner steps.
