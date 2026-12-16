# Developer entry points. Rust, Z3 and the end-to-end run execute inside the pinned toolchain
# image (`just image` first), so only Docker is needed for them; build output goes to the
# `cl-target` volume, as with scripts/dcargo.ps1. `py-test`, `web` and `openapi` run on the host
# and need Python 3.13 / Node 22 there.
set windows-shell := ["powershell", "-NoProfile", "-Command"]

dev := 'docker run --rm -v "' + justfile_directory() + ':/src" -v cl-cargo:/usr/local/cargo/registry -v cl-target:/target -e CARGO_TARGET_DIR=/target -e CONTRACTLENS_SOLVER=z3 -w /src contractlens-dev:local'

image:
    docker build -t contractlens-dev:local -f deploy/docker/dev.Dockerfile deploy/docker

build:
    {{dev}} cargo build --workspace --release --locked
    {{dev}} cargo build --locked -p contractlens-wasm-runtime -p contractlens-plugin-avro --profile wasm --target wasm32-unknown-unknown

test: build
    {{dev}} cargo test --workspace --release --locked

lint:
    {{dev}} cargo fmt --all --check
    {{dev}} cargo clippy --workspace --all-targets --locked -- -D warnings

e2e:
    {{dev}} bash scripts/e2e.sh

py-test:
    CONTRACTLENS_SERVER_BIN=${CONTRACTLENS_SERVER_BIN:-target/release/contractlens-server} pytest -q integrations/mcp services/ai-worker sdk/python

web:
    cd web && npm ci && npm test && npx next build

bench:
    {{dev}} cargo run --release --locked -p contractlens-cli --bin contractlens-bench -- bench/cases

bench-compile:
    {{dev}} cargo run --release --locked -p contractlens-cli --bin contractlens-bench -- --compile examples --out bench/results

bench-parity:
    {{dev}} cargo run --release --locked -p contractlens-cli --bin contractlens-bench -- --runtime-parity examples bench/cases --out bench/results

openapi:
    python scripts/gen-openapi.py

compose-up:
    sh deploy/compose/init.sh || true
    docker compose -f deploy/compose/docker-compose.yml up -d --build

spec-check:
    python scripts/spec/check.py

spec-trace:
    python scripts/spec/check.py --report

spec-contract-check:
    python scripts/gen-openapi.py
    git diff --exit-code schemas/openapi.json

spec-release-check: spec-check spec-contract-check bench
