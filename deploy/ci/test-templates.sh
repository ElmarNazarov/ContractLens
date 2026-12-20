#!/usr/bin/env bash
# Runs the CI gate templates (deploy/ci/gitlab-ci.yml and deploy/ci/github-contract-gate.yml)
# on a downstream repository built from examples/odata-mock, exactly as the CI jobs run their
# scripts, and checks exit codes and report artifacts.
#
#   bash deploy/ci/test-templates.sh [path/to/contractlens]
#
# Needs bash, git, python3 and a solver (CONTRACTLENS_SOLVER, default z3).
set -u
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
CL="${1:-$(command -v contractlens)}"
[ -x "$CL" ] || { echo "contractlens binary not found: $CL" >&2; exit 2; }
CL="$(cd "$(dirname "$CL")" && pwd)/$(basename "$CL")"
export CONTRACTLENS_SOLVER="${CONTRACTLENS_SOLVER:-z3}"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
FAIL=0
LAST=""

# Extract the GitLab job's script (same rule as scripts/e2e.sh) and the GitHub workflow's two
# gate steps (verify, then drift), and wrap the GitHub steps as the runner would: separate
# shells, the drift step still running after a failed verify step, the job failing if either did.
python3 - "$ROOT/deploy/ci/gitlab-ci.yml" "$ROOT/deploy/ci/github-contract-gate.yml" "$WORK" <<'PY'
import sys
gitlab, github, work = sys.argv[1:4]
lines = open(gitlab, encoding="utf-8").read().splitlines()
i, out = lines.index("  script:") + 1, []
while i < len(lines) and (lines[i].startswith("    ") or not lines[i].strip()):
    if lines[i].startswith("    - |"):
        i, block = i + 1, []
        while i < len(lines) and (lines[i].startswith("      ") or not lines[i].strip()):
            block.append(lines[i][6:])
            i += 1
        out.append("\n".join(block))
        continue
    if lines[i].startswith("    - "):
        out.append(lines[i][6:])
    i += 1
open(f"{work}/gitlab.sh", "w", encoding="utf-8").write("\n".join(out) + "\n")

lines = open(github, encoding="utf-8").read().splitlines()
steps = {}
for name in ("Verify and gate every mapping", "Schema drift against the base branch"):
    i = lines.index(f"      - name: {name}") + 1
    while not lines[i].startswith("        run: |"):
        i += 1
    i, block = i + 1, []
    while i < len(lines) and (lines[i].startswith("          ") or not lines[i].strip()):
        block.append(lines[i][10:])
        i += 1
    steps[name] = "\n".join(block) + "\n"
open(f"{work}/github-verify.sh", "w", encoding="utf-8").write(steps["Verify and gate every mapping"])
open(f"{work}/github-drift.sh", "w", encoding="utf-8").write(steps["Schema drift against the base branch"])
PY
cat > "$WORK/github.sh" <<'SH'
a=0; b=0
bash -e "$STEPS/github-verify.sh" || a=$?
bash -e "$STEPS/github-drift.sh" || b=$?
if [ "$a" != 0 ]; then exit "$a"; fi
exit "$b"
SH

run() { # run <template> <env...>: run a template's script in the downstream repo
  local t="$1"; shift
  LAST="$(env PATH="$(dirname "$CL"):$PATH" CI_DEFAULT_BRANCH=main CONTRACTLENS_BASE=origin/main STEPS="$WORK" "$@" bash -e "$WORK/$t.sh" 2>&1)"
}
expect() { # expect <code> <description> <template> [env...]
  local want="$1" what="$2"; shift 2
  run "$@"; local got=$?
  if [ "$got" = "$want" ]; then echo "ok   [$1] $what (exit $got)"; else echo "FAIL [$1] $what: want $want, got $got"; echo "$LAST" | tail -n 30; FAIL=1; fi
}
has() { # has <file>...: every report file exists and is non-empty
  for f in "$@"; do
    if [ -s "contractlens-report/$f" ]; then :; else echo "FAIL missing report contractlens-report/$f"; ls contractlens-report 2>/dev/null; FAIL=1; fi
  done
}
says() { if printf '%s' "$LAST" | grep -q -- "$1"; then :; else echo "FAIL output lacks: $1"; echo "$LAST" | tail -n 20; FAIL=1; fi; }

for T in gitlab github; do
  G="$WORK/$T-repo"
  mkdir -p "$G" && cp -r "$ROOT/examples/odata-mock/." "$G/" && rm -rf "$G/.contractlens" "$G/out" "$G/contractlens-report"
  git -C "$G" init -q -b main && git -C "$G" add -A && git -C "$G" -c user.email=ci@localhost -c user.name=ci commit -qm base
  git clone -q --bare "$G" "$WORK/$T-origin.git" && git -C "$G" remote add origin "$WORK/$T-origin.git" && git -C "$G" fetch -q origin
  cd "$G" || exit 2

  sed -i 's/"format": "date"}/"format": "date", "description": "posting date"}/' schemas/portal.schema.json
  expect 0 "schema change without semantic impact passes" "$T"
  has verify-invoice.json gate-invoice.json drift-schemas_portal.schema.json-invoice.json
  grep -q '"resultId": "' contractlens-report/verify-invoice.json || { echo "FAIL verify report has no result id"; FAIL=1; }
  grep -q '"passed": true' contractlens-report/gate-invoice.json || { echo "FAIL gate report does not pass"; FAIL=1; }

  sed -i 's|MaxLength="11" Nullable="false"/>|MaxLength="11" Nullable="false"><Annotation Term="Org.OData.Validation.V1.Pattern" String="^[0-9]+$"/></Property>|' schemas/metadata.xml
  rm -rf contractlens-report
  expect 4 "an inconclusive result fails the strict gate" "$T"
  has verify-invoice.json gate-invoice.json drift-schemas_metadata.xml-invoice.json
  expect 4 "CONTRACTLENS_STRICT=0 defers to policy.strictGate (true here): still fails" "$T" CONTRACTLENS_STRICT=0
  sed -i 's/strictGate: true/strictGate: false/' contractlens.yaml
  expect 4 "the template is strict by default whatever the project policy" "$T"
  rm -rf contractlens-report
  expect 3 "CONTRACTLENS_STRICT=0 and a non-strict policy: the gate passes the inconclusive result, drift still fails" "$T" CONTRACTLENS_STRICT=0
  grep -q '"passed": true' contractlens-report/gate-invoice.json || { echo "FAIL [$T] the non-strict gate did not pass"; FAIL=1; }
  says "unsupported_added"
  git checkout -q contractlens.yaml schemas/metadata.xml

  sed -i 's/"maxLength": 11}/"maxLength": 8}/' schemas/portal.schema.json
  rm -rf contractlens-report
  expect 3 "a narrowed target field is a validated violation" "$T"
  says "COUNTEREXAMPLE"
  has verify-invoice.json gate-invoice.json
  git checkout -q schemas/portal.schema.json

  git mv schemas/portal.schema.json schemas/portal-v2.schema.json
  sed -i 's|schemas/portal.schema.json|schemas/portal-v2.schema.json|' contractlens.yaml
  rm -rf contractlens-report
  expect 0 "a renamed schema is compared with its old revision" "$T"
  has drift-schemas_portal-v2.schema.json-invoice.json
  git reset -q --hard

  git rm -q schemas/portal.schema.json
  rm -rf contractlens-report
  run "$T"; got=$?
  if [ "$got" != 0 ]; then echo "ok   [$T] a deleted schema still referenced fails (exit $got)"; else echo "FAIL [$T] deleted schema passed"; FAIL=1; fi
  says "BREAKING: schemas/portal.schema.json was deleted"
  has drift-schemas_portal.schema.json.txt
  git reset -q --hard
  cd "$WORK" || exit 2
done

if [ $FAIL = 0 ]; then echo "CI TEMPLATES PASSED"; else echo "CI TEMPLATES FAILED"; fi
exit $FAIL
