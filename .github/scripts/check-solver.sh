#!/usr/bin/env bash
# Stop a job early when the pinned Z3 is missing: without it every proof is UNKNOWN and the failure would
# look like failed product tests. Usage: check-solver.sh [path/to/contractlens]
# With the CLI, `contractlens doctor` must report the pinned version and answer its smoke query. Without
# it, CONTRACTLENS_SOLVER (default z3) itself must report the version.
set -uo pipefail
PINNED=4.13.3
solver="${CONTRACTLENS_SOLVER:-z3}"
if [ $# -gt 0 ]; then
  out="$("$1" doctor 2>&1 | grep -E '^[A-Za-z]+ +(solver|solver-version|solver-smoke) ')"
  grep -qE "^ok +solver-version +z3 ${PINNED//./\\.} " <<<"$out" && grep -qE '^ok +solver-smoke ' <<<"$out" && ok=1 || ok=0
else
  out="$("$solver" --version 2>&1)"
  grep -qE "version ${PINNED//./\\.}( |$)" <<<"$out" && ok=1 || ok=0
fi
echo "$out"
[ "$ok" = 1 ] && exit 0
echo "::error title=Solver missing::this job needs Z3 $PINNED, but CONTRACTLENS_SOLVER=$solver does not provide it. The product tests were not run."
exit 1
