#!/usr/bin/env bash
# Measures the numeric targets of spec §5 (CL-NFR-07, -10, -11, -15, -21) and writes results.json
# and results.md. Runs inside the toolchain container (`just perf`) or on a Linux machine with
# Rust, Z3, Node and a Python that has wasmtime.
#
#   scripts/perf.sh [--smoke] [--out DIR]
#
# Run it on an otherwise idle machine: the report records the load before and after, and labels
# results certified only on the reference machine (8 vCPU, 32 GiB). It builds with the release
# and wasm profiles of Cargo.toml in a target directory of its own (target/perf), ignores
# CARGO_PROFILE_* variables, and refuses to measure if the profile cargo used still differs.
#
# --smoke runs every part with a few samples to check the harness; it uses the normal target
# directory and any profile overrides, gives no verdicts and writes to target/perf-smoke.
#
# Optional environment:
#   PERF_DATABASE_URL       PostgreSQL URL for the API server (default: its file store)
#   PERF_API_URL, PERF_API_TOKEN  measure a running deployment instead of a local server
#   PERF_RESTORE_REPORT     JSON report of a restore drill: backupSeconds, restoreSeconds, ok,
#                           jobsMatch, bundleReplayValid (rpoSeconds and rtoSeconds win if given)
#   PERF_BACKUP_INTERVAL_S  seconds between scheduled backups, needed for the RPO
#   PERF_COMMIT             commit to record when git cannot tell
#
# Exit code: 0 all targets passed (or smoke), 3 a target failed, 4 a target was not measured,
# anything else: the harness failed.
set -euo pipefail
cd "$(dirname "$0")/.."
SMOKE=()
OUT=""
while [ $# -gt 0 ]; do
  case "$1" in
    --smoke) SMOKE=(--smoke); shift ;;
    --out) OUT=${2:?--out needs a directory}; shift 2 ;;
    *) echo "usage: scripts/perf.sh [--smoke] [--out DIR]" >&2; exit 2 ;;
  esac
done
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
if [ ${#SMOKE[@]} -gt 0 ]; then
  OUT=${OUT:-$CARGO_TARGET_DIR/perf-smoke}
  if [ "$(realpath -m "$OUT")" = "$PWD/bench/perf/results" ]; then
    echo "smoke results do not belong in bench/perf/results" >&2
    exit 2
  fi
else
  OUT=${OUT:-bench/perf/results}
  for v in $(compgen -e CARGO_PROFILE_ || true); do unset "$v"; done
  export CARGO_TARGET_DIR="$CARGO_TARGET_DIR/perf"
fi
python3 -c 'import wasmtime' || { echo "the Python wrapper part needs wasmtime" >&2; exit 5; }
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

# cargo -v prints the compiler flags only for what it compiles, so these two crates are always
# recompiled: their command lines are the record of the effective profile.
touch crates/cli/src/bin/perf/main.rs crates/wasm-runtime/src/lib.rs
build() {
  cargo build -v --locked "$@" 2>> "$WORK/build.log" || { grep -vE '^ +(Fresh|Running|Dirty) ' "$WORK/build.log" >&2; exit 5; }
}
echo "perf: building" >&2
build --release -p contractlens-cli -p contractlens-server --bin contractlens-perf --bin contractlens-server
build -p contractlens-wasm-runtime --profile wasm --target wasm32-unknown-unknown
PERF="$CARGO_TARGET_DIR/release/contractlens-perf"
export CONTRACTLENS_RUNTIME_WASM="$CARGO_TARGET_DIR/wasm32-unknown-unknown/wasm/contractlens_wasm_runtime.wasm"
export PERF_SERVER_BIN="$CARGO_TARGET_DIR/release/contractlens-server"

# One part at a time: parts that share the CPU would measure each other.
"$PERF" machine --build-log "$WORK/build.log" --out "$WORK/machine.json" "${SMOKE[@]}"
"$PERF" load --out "$WORK/load-before.json"
"$PERF" engine --work "$WORK" "${SMOKE[@]}"
echo "perf: Python wrapper" >&2
python3 bench/perf/wrapper_bench.py "$WORK/artifacts/python" "$WORK/records.jsonl" "$WORK/python.json" "${SMOKE[@]}"
echo "perf: TypeScript wrapper" >&2
node bench/perf/wrapper_bench.mjs "$WORK/artifacts/ts" "$WORK/records-js.jsonl" "$WORK/typescript.json" "${SMOKE[@]}"
echo "perf: API under load" >&2
node bench/perf/http_load.mjs "$WORK/api.json" "${SMOKE[@]}"
"$PERF" load --out "$WORK/load-after.json"

REPORT=(report --work "$WORK" --out "$OUT" "${SMOKE[@]}")
[ -z "${PERF_RESTORE_REPORT:-}" ] || REPORT+=(--restore-report "$PERF_RESTORE_REPORT")
[ -z "${PERF_BACKUP_INTERVAL_S:-}" ] || REPORT+=(--backup-interval "$PERF_BACKUP_INTERVAL_S")
"$PERF" "${REPORT[@]}"
