# Developer entry points. Rust runs in the pinned toolchain image (scripts/dcargo.ps1 on Windows).
set windows-shell := ["powershell", "-NoProfile", "-Command"]

image:
    docker build -t contractlens-dev:local -f deploy/docker/dev.Dockerfile deploy/docker

build:
    cargo build --workspace --release
    cargo build -p contractlens-wasm-runtime -p contractlens-plugin-avro --profile wasm --target wasm32-unknown-unknown

test: build
    cargo test --workspace --release

lint:
    cargo fmt --all --check
    cargo clippy --workspace --all-targets -- -D warnings

e2e:
    bash scripts/e2e.sh

py-test:
    CONTRACTLENS_SERVER_BIN=target/release/contractlens-server pytest -q integrations/mcp services/ai-worker sdk/python

web:
    cd web && npm ci && npm test && npx next build

bench:
    cargo run --release -p contractlens-cli --bin contractlens-bench -- bench/cases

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
