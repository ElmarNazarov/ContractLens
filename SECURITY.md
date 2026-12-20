# Security

## Reporting a vulnerability

Report vulnerabilities privately. Do not open a public issue. Use the repository's private
vulnerability reporting (GitHub "Security" tab, "Report a vulnerability") once the maintainer enables
it. Until then, contact a maintainer directly. Include:

- the affected component (CLI, server, MCP, AI worker, SDK, web UI, plugin host, deployment files);
- the version or commit;
- a reproduction. Use synthetic schemas and data, never customer material;
- whether the issue can produce a false PROVED, leak data across projects, or escape a sandbox.

A report that ContractLens can give a false PROVED is treated as a P0, the same severity as a sandbox
escape (spec §8.2).

## Supported versions

ContractLens is pre-release. No version has been released, so fixes land on `main` only. Once releases
exist, this table will list which of them receive security fixes.

| Version | Supported |
|---|---|
| `main` (pre-release) | yes |
| any tagged release | none published yet |

## Disclosure

Proposed defaults, until the maintainer confirms them:

1. Acknowledge the report within 5 working days.
2. Agree a severity and a fix or mitigation plan with the reporter within 30 days.
3. Publish an advisory after the fix is released, or after 90 days, whichever comes first, unless the
   reporter and the maintainer agree otherwise.
4. Credit the reporter in the advisory if they want it.

## Threat model

[`docs/threat-model.md`](docs/threat-model.md) covers every threat in Master spec §11 and every
threat category in §17.3. Each row gives the asset, attacker assumption, entry point, mitigation, the
tests that verify it, and the residual risk. `python scripts/spec/check.py` fails if a threat is missing
or a cited test does not exist.

ContractLens treats every input as untrusted: schemas, mapping specs, plugin modules, compiled
artifacts, bundles, webhook payloads, AI provider output and solver output.

## Deployment hardening

- Personal mode refuses non-loopback binds. Team mode requires tokens or OIDC.
- The Helm chart isolates verification workers with a NetworkPolicy: no ingress, egress only to
  PostgreSQL and DNS. Add your own policies for the other components.
- All images run as non-root users. Do not mount the Docker socket into workers.
- Keep the bundle signing key, webhook secrets and AI token outside the image (`*_FILE` settings).
- Team mode refuses plain HTTP on a non-loopback address unless TLS is configured or a
  TLS-terminating proxy is declared; the Helm chart refuses an ingress without TLS.
- Secret rotation, access revocation and incident steps: [runbook](docs/operations/runbook.md).
- Keep the metrics listener on the monitoring network only (`deploy/observability/README.md`).
- Verify release archives with `scripts/release/verify.sh` before installing
  ([`docs/guides/install.md`](docs/guides/install.md#verify-a-release)).

## Supply chain

CI checks licenses and advisories (`cargo deny` with `deny.toml`, `cargo audit`), audits Python and npm
dependencies (`pip-audit`, `npm audit`), scans the full history for secrets (gitleaks), writes CycloneDX
and SPDX SBOMs, and scans the images for critical and high vulnerabilities (trivy). Actions are pinned by
commit SHA, CI images by digest, and dependencies by lockfile. Exceptions in `deny.toml` and
`.trivyignore` need a named maintainer review.

## Known gaps

- **Open denial of service (found 2026-12-20 by the parser fuzz tests):** a mapping, project file or YAML
  schema with deep block nesting overflows the stack in the YAML loader and aborts the CLI or server
  process before the depth limit applies. The regression tests
  `crates/core/tests/fuzz_parsers.rs::deep_nesting_is_rejected_without_crashing` and
  `crates/import/tests/fuzz_parsers.rs::deep_yaml_nesting_is_rejected_without_crashing` fail until
  `crates/core/src/srcmap.rs` stops using the recursive loader. Reproduced against a local
  personal-mode server: one 20 KB YAML schema sent to `POST /v1/projects/{id}/schemas` stopped it.
- The runtime images still carry the package managers of their base images. A trivy scan on
  2026-12-20 found fixable HIGH advisories in the copies of pip, setuptools, msgpack and urllib3 in
  the MCP and AI-worker images (5 each) and 35 fixable CRITICAL/HIGH advisories in the npm bundled
  with Node.js in the web image (`tar`, `cross-spawn`, `brace-expansion` and others). The server image
  had none. The CI `deploy` job fails until `deploy/docker` removes or updates them.
- Release signing and provenance are wired into `.github/workflows/release.yml`, but the workflow is a dry
  run until the maintainer sets the signing identity, the registry and the protected `release`
  environment.
- Base images in `deploy/docker` are pinned by tag, not digest.
- OIDC has not been tested against a live identity provider. Secret rotation is manual.
- Retention expiry of complements and evidence is not automated (CL-FR-37).

`python scripts/spec/check.py --report` lists every open gap.
