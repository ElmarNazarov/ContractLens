# Compatibility matrix

What each platform has been run on, and how (spec §2 "Delivery", §10, §18; CL-NFR-22). Read this page
together with [`specs/traceability.yaml`](../specs/traceability.yaml). ContractLens
is pre-release, so nothing here is "certified" yet. A profile becomes certified only when the
maintainer accepts its evidence (spec §16.3, CL-T-34).

## Levels

| Level | Meaning |
|---|---|
| reference | The full CI suite runs here: workspace tests, wrapper parity, PostgreSQL, the end-to-end run, the benchmark and coverage. Proof claims are made for this platform. |
| smoke | A CI job builds the CLI and runs `scripts/smoke-portable.*`: `doctor`, a validated counterexample (exit 3), an approved explicit loss (exit 0), and bundle keygen/export/verify including a tampered bundle. Nothing more is claimed. |
| development | Used by contributors to build and run the reference image (for example Windows with Docker). It is not a deployment target. |

## Platforms

| Platform | Level | Solver | CI job | Status |
|---|---|---|---|---|
| Linux x86_64, `rust:1.100-trixie` container (Debian 13) | reference | `z3` binary 4.13.3 (Debian `4.13.3-1`) | `rust`, `python`, `node`, `coverage`, `fuzz`, `contract-gate`, `docs-smoke` | runs in CI |
| Linux x86_64, Compose team stack (PostgreSQL 17) | reference | as above, inside `contractlens/server` | `deploy` (image builds and scans), `compose-smoke` | runs in CI |
| Kubernetes via Helm chart `deploy/helm/contractlens` | reference (render and lint only) | as above | `deploy` (`helm lint`, NetworkPolicy check, Helm 4.3.3) | no cluster run recorded |
| macOS 14 arm64 (`macos-14` runner) | smoke | `python:verifier/solver-supervisor/z3_runner.py` with `z3-solver==4.13.3.0` | `portable-smoke` | job added, no run recorded yet |
| Windows Server 2025 x64 (`windows-2025` runner) | smoke | `python:` runner as above (the Windows wheel ships no `z3` executable, ADR 0002) | `portable-smoke` | job added, no run recorded yet |
| Windows 11 with Docker Desktop | development | inside `contractlens-dev:local` | none (`scripts/dcargo.ps1`, `scripts/de2e.ps1`) | used for development |

A row marked "no run recorded yet" turns into evidence only when a CI run of that job is linked from
`traceability.yaml` (CL-NFR-22, CL-T-34).

## Pinned versions

| Component | Version | Pinned in |
|---|---|---|
| Rust toolchain | 1.100.1 (clippy, rustfmt, `wasm32-unknown-unknown`) | `rust-toolchain.toml`, `deploy/docker/*.Dockerfile` |
| Coverage toolchain | `nightly-2026-12-01` + `cargo-llvm-cov` 0.9.4 | `scripts/ops/tools.Dockerfile`, CI job `coverage` |
| Z3 | 4.13.3 (Debian `4.13.3-1`, PyPI `z3-solver==4.13.3.0`) | Dockerfiles, CI, ADR 0002 |
| Python | 3.12 and 3.13 (requires `>=3.12`) | `pyproject.toml`, `uv.lock`, CI matrix |
| Python dependencies | exact versions | `uv.lock` (`uv sync --frozen`) |
| wasmtime (Python wrappers) | 51.0.0 | `pyproject.toml` (`wrappers` group), CI |
| Node.js | 22 | CI `node` job, `deploy/docker/web.Dockerfile` |
| npm dependencies | exact versions | `web/package-lock.json`, `sdk/typescript/package-lock.json` |
| PostgreSQL | 17 | `deploy/compose/docker-compose.yml`, CI service |
| Helm | 4.3.3 | CI `deploy` job |
| Prometheus rules | promtool 3.17.0 | CI `deploy` job |
| GitHub Actions and CI images | commit SHA / image digest | `.github/workflows/*.yml` |

## Interface versions

| Interface | Version | Contract |
|---|---|---|
| REST API | v1 | [`schemas/openapi.json`](../schemas/openapi.json) |
| JSON Schemas (2020-12) | v1 | [`schemas/`](../schemas): mapping document, loss policy, fixture file, schema IR, transform IR, obligation, verification report, stored result, bundle manifest |
| MCP tools | v1 | [`schemas/mcp/tools.v1.json`](../schemas/mcp/tools.v1.json) |
| Mapping DSL | `contractlens.io/v1` | [`schemas/mapping/mapping.v1.json`](../schemas/mapping/mapping.v1.json), `crates/core/src/dsl.rs`, [`docs/proof-scope.md`](proof-scope.md) |
| Contract bundle | manifest v1 | [`schemas/bundle/manifest.v1.json`](../schemas/bundle/manifest.v1.json) |
| WASM runtime ABI | pinned by runtime digest (`CONTRACTLENS_RUNTIME_SHA256`) | `crates/compile/src/runtime.rs` |
| CLI | exit codes 0/2/3/4/5 | [`docs/reference/cli.md`](reference/cli.md) |

The contracts are generated from the code and checked by the tests; `just contracts` regenerates them.
CI compares them with the latest release (before the first one, with `main`) and fails on a breaking change
that is not listed with a reason in [`specs/contract-breaks.json`](../specs/contract-breaks.json).
An editor can validate a mapping while you type, for example with the YAML language server:
`# yaml-language-server: $schema=<path or URL of mapping.v1.json>`.

The status of each contract is listed under `protocols` in `traceability.yaml`.

## Evidence behind this page

| Check | Result | Run |
|---|---|---|
| Branch coverage (`scripts/ops/coverage.sh`, `cargo-llvm-cov --branch`, pinned nightly) | grammar 91.0%, types 93.8%, encoding 88.3%, authority 85.5%, security 89.9% (whole Rust workspace); Python auth/redaction 99.0% (MCP server and AI-worker suites). Target 85%, every group enforced | local container run, 2026-12-21 |
| `cargo deny check` | advisories, bans, licenses and sources pass | local container run |
| `cargo audit` | no vulnerability among 250 crates | same |
| `pip-audit` (locked Python set) and `npm audit` (web, TypeScript SDK) | no known vulnerability | same |
| gitleaks 8.30.1, full history of all local branches | 4 findings, all the public sample GUID in the `odata-mock` fixtures; allowlisted by exact value in `.gitleaks.toml`, then no findings | local container run, 2026-12-20 |
| Parser fuzz tests (`crates/core/tests/fuzz_parsers.rs`, `crates/import/tests/fuzz_parsers.rs`) | Found and fixed two defects: deep YAML block nesting aborted the process with a stack overflow (`srcmap::parse` now pulls parser events iteratively), and a mapping key with an unclosed `[` panicked in the error-path translation. After the fixes: no panic and no limit breach at 50000 mutations per seed (mappings) and 20000 (schemas); every nesting case ends in `LIMIT_DEPTH` or `SYNTAX` | local container run (debug build), 2026-12-20 |
| Release verification (`scripts/release/test-verify.sh`, cosign v3.1.7, offline) | 8 of 8 cases pass | local container run, 2026-12-20 |
| Source SBOMs (`scripts/ops/sbom.sh`: cargo-cyclonedx `--target all`, uv export, npm sbom) | CycloneDX for 8 Rust crates, the locked Python set (82 packages) and both npm packages, plus SPDX for npm; every Cargo.lock registry crate is listed | local container run, 2026-12-20 |
| Image scan (trivy 0.77.0, CRITICAL/HIGH with a fix available) | server: 0; MCP and AI worker: 5 each (pip-vendored msgpack and urllib3, setuptools); web: 35 (the npm bundled with Node.js). Image SBOMs from syft 1.58.0 parse and list 2691 to 3062 components | local `contractlens/*:local` images built earlier on 2026-12-20 with the current `deploy/docker` Dockerfiles |
| macOS and Windows smoke | not run yet | CI job `portable-smoke` |

These are local measurements, not CI evidence. CI evidence replaces them once the jobs have run.
