# Developer entry points. They work from PowerShell on Windows and from sh on Linux and macOS.
# Rust, Z3, the end-to-end run, coverage and the supply-chain tools run inside the pinned images
# (`just image`, then `just ops-image`), so only Docker is needed for them. Build output goes to the
# `cl-target` volume, as with scripts/dcargo.ps1. The Python recipes use uv and the committed uv.lock
# (`uv sync --frozen`); the web recipes need Node 22 on the host and fetch the pinned pnpm with npx.
set windows-shell := ["powershell", "-NoProfile", "-Command"]

python := if os_family() == "windows" { "python" } else { "python3" }
mount := '-v "' + justfile_directory() + ':/src" -v cl-cargo:/usr/local/cargo/registry -v cl-target:/target -e CARGO_TARGET_DIR=/target -e CONTRACTLENS_SOLVER=z3 -w /src'
dev := 'docker run --rm ' + mount + ' contractlens-dev:local'
ops := 'docker run --rm ' + mount + ' contractlens-ops:local'
# Mandatory integration tests: a missing wasmtime, node, Python wrapper runtime or plugin module fails
# the run instead of skipping (the same settings as CI).
strict := '-e CONTRACTLENS_REQUIRE_INTEGRATION=1 -e CONTRACTLENS_REQUIRE_WRAPPER_TESTS=1 -e CONTRACTLENS_REQUIRE_PLUGIN=1 -e CONTRACTLENS_TEST_PYTHON=/opt/venv/bin/python'
devstrict := 'docker run --rm ' + mount + ' ' + strict + ' contractlens-dev:local'
pnpm := 'npx --yes pnpm@10.34.10 --dir web'
server_bin := env('CONTRACTLENS_SERVER_BIN', justfile_directory() / 'target' / 'release' / 'contractlens-server')

image:
    docker build -t contractlens-dev:local -f deploy/docker/dev.Dockerfile deploy/docker

# Coverage, supply-chain and release-verification tools on top of the dev image.
ops-image: image
    docker build -t contractlens-ops:local -f scripts/ops/tools.Dockerfile scripts/ops

build:
    {{dev}} cargo build --workspace --release --locked
    {{dev}} cargo build --locked -p contractlens-wasm-runtime -p contractlens-plugin-avro -p contractlens-plugin-gtin --profile wasm --target wasm32-unknown-unknown

# Workspace tests; wrapper tests use wasmtime in the image's /opt/venv (CONTRACTLENS_TEST_PYTHON).
test: build
    {{devstrict}} cargo test --workspace --release --locked

# Bounded parser fuzzing: mutations per seed (CI runs 20000).
fuzz iterations="2000":
    {{dev}} sh -c "CONTRACTLENS_FUZZ_ITERATIONS={{iterations}} cargo test --release --locked -p contractlens-core -p contractlens-import --test fuzz_parsers"

lint:
    {{dev}} cargo fmt --all --check
    {{dev}} cargo clippy --workspace --all-targets --locked -- -D warnings

e2e:
    {{devstrict}} bash scripts/e2e.sh

py-sync:
    uv sync --frozen

py-lint: py-sync
    uv run --frozen ruff check integrations services sdk/python bench scripts examples verifier deploy .github/scripts
    uv run --frozen mypy -p contractlens_mcp -p contractlens_ai -p contractlens
    uv run --frozen mypy scripts/spec scripts/ops scripts/release deploy/observability .github/scripts

# Package tests start the server: set CONTRACTLENS_SERVER_BIN to a built contractlens-server.
py-test: py-sync
    uv run --frozen pytest -q -rs scripts/spec scripts/ops scripts/release scripts/test_docs_smoke.py .github/scripts deploy/observability
    {{ if os_family() == "windows" { "$env:CONTRACTLENS_SERVER_BIN = '" + server_bin + "'; " } else { "CONTRACTLENS_SERVER_BIN='" + server_bin + "' " } }}uv run --frozen pytest -q -rs integrations/mcp services/ai-worker sdk/python

web:
    {{pnpm}} install --frozen-lockfile
    {{pnpm}} typecheck
    {{pnpm}} test
    {{pnpm}} build

# The walkthrough and live tests need contractlens-server in personal mode on CONTRACTLENS_API_URL
# (127.0.0.1:8080). The team tests start their own server from CONTRACTLENS_SERVER_BIN.
# Playwright with axe in English and Russian, after `just web`.
web-e2e *args:
    {{pnpm}} exec playwright install chromium
    {{pnpm}} test:e2e {{args}}

# CLI, REST, both SDKs and MCP must agree (CL-T-30). Runs in the ops image.
conformance: build
    {{ops}} sh -c "npm --prefix sdk/typescript ci && npm --prefix sdk/typescript run build && UV_PROJECT_ENVIRONMENT=/opt/venv uv sync --frozen --inexact -q && /opt/venv/bin/python scripts/conformance.py --cli /target/release/contractlens --server /target/release/contractlens-server"

bench:
    {{dev}} cargo run --release --locked -p contractlens-cli --bin contractlens-bench -- bench/cases

bench-compile:
    {{dev}} cargo run --release --locked -p contractlens-cli --bin contractlens-bench -- --compile examples --out bench/results

bench-parity:
    {{dev}} cargo run --release --locked -p contractlens-cli --bin contractlens-bench -- --runtime-parity examples bench/cases --out bench/results

# Numeric performance targets of spec §5; run on an idle machine (`just perf --smoke` only checks the harness).
perf *args:
    {{dev}} bash scripts/perf.sh {{args}}

openapi:
    {{python}} scripts/gen-openapi.py

# Regenerate every published contract in schemas/ after a change of the API, the document formats or
# the MCP tools; review the diff (SD-04).
contracts: openapi
    {{dev}} cargo run --release --locked -p contractlens-cli --example gen-schemas
    uv run --frozen python scripts/gen-mcp-tools.py

# Offline link and anchor check of the Markdown docs (host Python only).
docs-smoke:
    {{python}} scripts/docs_smoke.py links

# Runs the documented commands with the release build and diffs docs/reference/cli.md.
docs-smoke-full: build
    {{dev}} bash scripts/docs-smoke.sh --bin-dir /target/release

cli-reference: build
    {{dev}} python3 scripts/gen-cli-reference.py --bin /target/release/contractlens

compose-smoke:
    bash scripts/docs-smoke.sh --compose

[unix]
compose-up:
    sh deploy/compose/init.sh || true
    docker compose -f deploy/compose/docker-compose.yml up -d --build

[windows]
compose-up:
    if (-not (Test-Path deploy/compose/.env)) { bash deploy/compose/init.sh }
    docker compose -f deploy/compose/docker-compose.yml up -d --build

# Needs `just build` for the server binary that the MCP tests start.
coverage:
    {{ops}} sh -c "UV_PROJECT_ENVIRONMENT=/opt/venv uv sync --frozen --inexact -q && PYTHON=/opt/venv/bin/python CONTRACTLENS_SERVER_BIN=/target/release/contractlens-server bash scripts/ops/coverage.sh"

# gitleaks needs a regular clone: a git worktree's .git points outside /src.
# cargo-deny with its negative controls, cargo-audit, pip-audit, pnpm/npm audit, gitleaks (full history).
supply-chain:
    {{ops}} cargo deny check
    {{ops}} bash .github/scripts/test-deny-policy.sh
    {{ops}} cargo audit
    {{ops}} sh -c "uv export --frozen --no-emit-workspace --all-groups -q -o /tmp/req.txt && pip-audit --strict --disable-pip --progress-spinner off -r /tmp/req.txt"
    {{ops}} pnpm --dir web audit --audit-level=high
    npm --prefix sdk/typescript audit --package-lock-only --audit-level=high
    {{ops}} gitleaks git --no-banner --redact --exit-code 1 --log-opts=--all .
    {{ops}} bash .github/scripts/test-gitleaks-config.sh

sbom:
    {{ops}} bash scripts/ops/sbom.sh /target/sbom

release-verify-test:
    {{ops}} bash scripts/release/test-verify.sh

# Python and npm packages as release files in target/packages, each installed and imported once.
release-packages:
    {{ops}} bash scripts/release/build-packages.sh /target/packages

# Workflows and shell scripts, with the same pinned linters as CI.
lint-ci:
    docker run --rm -v "{{justfile_directory()}}:/w:ro" -w /w rhysd/actionlint:1.7.12@sha256:b1934ee5f1c509618f2508e6eb47ee0d3520686341fec936f3b79331f9315667
    docker run --rm -v "{{justfile_directory()}}:/w:ro" -w /w --entrypoint sh rhysd/actionlint:1.7.12@sha256:b1934ee5f1c509618f2508e6eb47ee0d3520686341fec936f3b79331f9315667 -c "find .github deploy scripts -name '*.sh' -exec shellcheck --severity=warning --exclude=SC2164 {} +"

# Chart install, job, upgrade and uninstall on a throwaway kind cluster (needs kind, helm and kubectl).
helm-kind-smoke:
    docker build -f deploy/docker/server.Dockerfile -t contractlens/server:local .
    docker build -f deploy/docker/web.Dockerfile -t contractlens/web:local .
    bash scripts/ops/helm-kind-smoke.sh contractlens/server:local contractlens/web:local

spec-check:
    {{python}} scripts/spec/check.py

spec-trace:
    {{python}} scripts/spec/check.py --report

# The committed contracts in schemas/ are exactly what the code generates.
spec-contract-check:
    {{python}} scripts/gen-openapi.py --check
    {{dev}} cargo run --release --locked -p contractlens-cli --example gen-schemas -- --check
    uv run --frozen python scripts/gen-mcp-tools.py --check

# No breaking change of the published contracts since the latest release tag or, before the first release,
# since the merge base with origin/main (`just contract-compat --base REV` for another revision).
contract-compat *args:
    {{python}} scripts/spec/contract_compat.py {{args}}

# `check.py --release` fails until the maintainer has accepted every RTM entry.
# Everything a release candidate needs (spec §14); expected to fail before maintainer acceptance.
spec-release-check: spec-check spec-contract-check bench e2e supply-chain sbom release-verify-test
    {{python}} scripts/spec/check.py --release
