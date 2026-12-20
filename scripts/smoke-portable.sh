#!/usr/bin/env bash
# Portable CLI smoke (spec §2 "macOS arm64 and Windows toolchain smoke", §10, §18; CL-NFR-22, CL-T-34).
# Usage: scripts/smoke-portable.sh [path/to/contractlens]
# Needs a built CLI, a solver (CONTRACTLENS_SOLVER=z3 or python:verifier/solver-supervisor/z3_runner.py
# with z3-solver==4.13.3.0) and python3 for the tamper case. Uses only POSIX tools (no GNU sed -i,
# no /tmp assumptions), so it runs on macOS and Linux; scripts/smoke-portable.ps1 is the Windows twin.
# The result is smoke evidence for docs/compatibility.md, never "certified".
set -u
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CL="${1:-$ROOT/target/release/contractlens}"
[ -x "$CL" ] || { echo "contractlens binary not found: $CL" >&2; exit 2; }
# The smoke runs in a temporary copy of the example, so a relative path must be resolved first.
CL="$(cd "$(dirname "$CL")" && pwd)/$(basename "$CL")"
PY="${PYTHON:-python3}"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/cl-smoke.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT
cp -R "$ROOT/examples/status-collision" "$WORK/ex"
cd "$WORK/ex"
FAIL=0
expect() { # expect <code> <description> <command...>
  want=$1; what=$2; shift 2
  "$@" > "$WORK/last.out" 2>&1
  got=$?
  if [ "$got" = "$want" ]; then echo "ok   [$got] $what"; else echo "FAIL [$got, want $want] $what"; sed 's/^/     /' "$WORK/last.out" | head -40; FAIL=1; fi
}
expect 0 "version" "$CL" --version
expect 0 "doctor finds the pinned solver" "$CL" doctor
expect 3 "status collision is a validated counterexample (exit 3)" "$CL" verify mappings/order-to-invoice.yaml
grep -q "COUNTEREXAMPLE" "$WORK/last.out" || { echo "FAIL verify output lacks COUNTEREXAMPLE"; FAIL=1; }
expect 0 "approved explicit loss verifies (exit 0)" "$CL" verify mappings/order-to-invoice.explicit-loss.yaml
expect 0 "bundle keygen" "$CL" bundle keygen keys/team
expect 0 "bundle export (signed)" "$CL" bundle export latest --key keys/team.key --out bundle.zip
expect 0 "bundle verify with the trusted key" "$CL" bundle verify bundle.zip --trusted keys/team.pub
expect 3 "bundle verify without a trusted key is refused" "$CL" bundle verify bundle.zip
"$PY" - <<'PY'
import zipfile
src = zipfile.ZipFile("bundle.zip")
with zipfile.ZipFile("tampered.zip", "w", zipfile.ZIP_STORED) as out:
    for i in src.infolist():
        data = src.read(i.filename)
        if i.filename == "mapping.yaml":
            data = data.replace(b"void", b"open")
        out.writestr(i.filename, data)
PY
expect 3 "tampered bundle is rejected" "$CL" bundle verify tampered.zip --trusted keys/team.pub
if [ "$FAIL" = 0 ]; then echo "PORTABLE SMOKE PASSED ($(uname -s) $(uname -m))"; else echo "PORTABLE SMOKE FAILED"; fi
exit "$FAIL"
