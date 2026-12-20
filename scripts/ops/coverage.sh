#!/usr/bin/env bash
# Branch coverage (CL-NFR-18): instrumented test run of the Rust workspace with cargo-llvm-cov on the
# pinned nightly (branch coverage needs it), plus pytest --cov-branch for the MCP auth and AI-worker
# redaction code. Writes lcov/JSON/Markdown under $COVERAGE_OUT (default target/coverage) and prints the
# per-module table. Runs in contractlens-ops:local (`just coverage`) or in the CI coverage job.
#
# The 85% target applies to the critical groups in scripts/ops/coverage-policy.json. A group below the
# target is reported with its measured value; only groups listed as "enforced" fail the run. Never lower
# the target or exclude code to make a run pass.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"
: "${CARGO_TARGET_DIR:=$ROOT/target}"
export CARGO_TARGET_DIR
OUT="${COVERAGE_OUT:-$CARGO_TARGET_DIR/coverage}"
NIGHTLY="${CONTRACTLENS_COVERAGE_TOOLCHAIN:-nightly-2026-12-01}"
mkdir -p "$OUT"

# The WASM runtime and the reference plugin are loaded by the compile/CLI/server tests (stable build).
cargo build --locked -p contractlens-wasm-runtime -p contractlens-plugin-avro -p contractlens-plugin-gtin --profile wasm --target wasm32-unknown-unknown

cargo "+$NIGHTLY" llvm-cov clean --workspace
cargo "+$NIGHTLY" llvm-cov --workspace --locked --branch --no-report --no-fail-fast -- --test-threads 2
cargo "+$NIGHTLY" llvm-cov report --branch --lcov --output-path "$OUT/rust.lcov"
cargo "+$NIGHTLY" llvm-cov report --branch --json --summary-only --output-path "$OUT/rust-summary.json"

# Python: MCP authentication and AI-worker redaction (the security-relevant Python code).
if [ "${COVERAGE_SKIP_PYTHON:-0}" != "1" ]; then
  py="${PYTHON:-python3}"
  "$py" -m pytest -q -p no:cacheprovider --cov=contractlens_mcp --cov=contractlens_ai --cov-branch \
    --cov-report="lcov:$OUT/python.lcov" integrations/mcp/tests services/ai-worker/tests
fi

# shellcheck disable=SC2046 # zero or one file without spaces
python3 scripts/ops/coverage_report.py --policy scripts/ops/coverage-policy.json --root "$ROOT" \
  --markdown "$OUT/coverage.md" --json "$OUT/coverage.json" "$OUT/rust-summary.json" $(ls "$OUT"/python.lcov 2>/dev/null)
