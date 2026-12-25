#!/usr/bin/env bash
# Backup/restore drill for the Compose team stack (CL-NFR-21): seed (or reuse) a verified
# mapping and a bundle, back up, destroy the metadata database and the data volume,
# restore, and check that the restored system serves the same jobs, holds every CAS object
# with its digest, and replays the bundle. Writes a JSON report with the measured times.
#
#   CONTRACTLENS_TOKEN=<token> scripts/restore-drill.sh [--report FILE] [--bundle ID --job ID]
#
# Seeding needs a second principal for the approval (separation of duties): set
# CONTRACTLENS_REVIEWER=<principal> and CONTRACTLENS_REVIEWER_TOKEN=<its token>. Without them
# the synthetic drill project is created with allowSelfApproval (drill environments only).
#
# Run from the repository root with the stack up (deploy/compose, team profile). DESTRUCTIVE:
# it drops the stack's database and wipes its data volume; use a drill environment only.
# The times it reports are measurements of this run on this machine, not a certification.
set -euo pipefail
API=${CONTRACTLENS_API:-http://127.0.0.1:8080}
TOKEN=${CONTRACTLENS_TOKEN:?set CONTRACTLENS_TOKEN to an API token of the stack}
COMPOSE=${CONTRACTLENS_COMPOSE:-docker compose -f deploy/compose/docker-compose.yml}
REPORT=restore-drill-report.json
BUNDLE=""; JOB=""
while [ $# -gt 0 ]; do
  case "$1" in
    --report) REPORT=$2; shift 2 ;;
    --bundle) BUNDLE=$2; shift 2 ;;
    --job) JOB=$2; shift 2 ;;
    *) echo "usage: $0 [--report FILE] [--bundle ID --job ID]" >&2; exit 2 ;;
  esac
done
now() { date +%s.%N; }
api() { # api METHOD PATH [JSON]; AS_TOKEN overrides the caller's token
  local tok=${AS_TOKEN:-$TOKEN}
  if [ $# -ge 3 ]; then
    curl -fsS -X "$1" -H "authorization: Bearer $tok" -H 'content-type: application/json' --data "$3" "$API$2"
  else
    curl -fsS -X "$1" -H "authorization: Bearer $tok" "$API$2"
  fi
}
field() { python3 -c 'import json,sys
v=json.load(sys.stdin)
for k in sys.argv[1].split("."): v=v[int(k)] if isinstance(v,list) else v[k]
print(json.dumps(v,sort_keys=True) if isinstance(v,(dict,list,bool)) or v is None else v)' "$1"; }
job_view() { python3 -c 'import json,sys
j=json.load(sys.stdin)
print(json.dumps({k:j.get(k) for k in ("id","state","result")},sort_keys=True))'; }
wait_job() {
  for _ in $(seq 1 300); do
    case "$(api GET "/v1/verification-jobs/$1" | field state)" in succeeded|failed|cancelled) return 0 ;; esac
    sleep 1
  done
  echo "job $1 did not finish" >&2; return 1
}
wait_healthy() {
  for _ in $(seq 1 600); do curl -fsS "$API/ready" >/dev/null 2>&1 && return 0; sleep 0.5; done
  echo "API did not become healthy" >&2; return 1
}

started=$(date -u +%Y-%m-%dT%H:%M:%SZ)
wait_healthy
if [ -z "$BUNDLE" ]; then
  # Synthetic fixtures only (no customer schemas).
  FX=$(mktemp)
  python3 - > "$FX" <<'PY'
import json
order = {"title":"Order","type":"object","required":["id","status"],"properties":{"id":{"type":"string","maxLength":20},"status":{"type":"string","enum":["new","paid","void"]}}}
invoice = {"title":"Invoice","type":"object","required":["ref","state"],"properties":{"ref":{"type":"string","maxLength":20},"state":{"type":"string","enum":["open","done","void"]}}}
# No equivalence and no accepted loss: a contract weakening needs a second domain reviewer even
# where self-approval is allowed, and the drill may have a single token.
mapping = ("apiVersion: contractlens.io/v1\nname: order-invoice\nsource: erp#Order\ntarget: acc#Invoice\n"
  "mode: preserve_selected\npreserve: [id, status]\n"
  "mapping:\n  ref: {op: field, path: id}\n  state: {op: map_enum, value: {op: field, path: status}, cases: {new: open, paid: done, void: void}}\n")
print(json.dumps({"erp": {"name":"erp","format":"jsonschema","text":json.dumps(order)},
                  "acc": {"name":"acc","format":"jsonschema","text":json.dumps(invoice)},
                  "mapping": {"text": mapping}}))
PY
  fx() { python3 -c 'import json,sys; print(json.dumps(json.load(open(sys.argv[2]))[sys.argv[1]]))' "$1" "$FX"; }
  if [ -n "${CONTRACTLENS_REVIEWER_TOKEN:-}" ]; then
    pid=$(api POST /v1/projects '{"name":"restore-drill"}' | field id)
    api POST "/v1/projects/$pid/members" "{\"principal\":\"${CONTRACTLENS_REVIEWER:?set CONTRACTLENS_REVIEWER}\",\"role\":\"Reviewer\"}" >/dev/null
  else
    pid=$(api POST /v1/projects '{"name":"restore-drill","allowSelfApproval":true}' | field id)
  fi
  api POST "/v1/projects/$pid/schemas" "$(fx erp)" >/dev/null
  api POST "/v1/projects/$pid/schemas" "$(fx acc)" >/dev/null
  mid=$(api POST "/v1/projects/$pid/mappings" "$(fx mapping)" | field mapping.id)
  rev=$(api GET "/v1/mappings/$mid" | field latestRevisionId)
  vid=$(AS_TOKEN=${CONTRACTLENS_REVIEWER_TOKEN:-} api POST "/v1/mappings/$mid/approve" "{\"revisionId\":\"$rev\"}" | field id)
  JOB=$(api POST "/v1/mapping-versions/$vid/verification-jobs" | field id)
  wait_job "$JOB"
  BUNDLE=$(api POST "/v1/mapping-versions/$vid/bundle" | field id)
  rm -f "$FX"
fi
[ -n "$JOB" ] || { echo "--bundle needs --job" >&2; exit 2; }
job_before=$(api GET "/v1/verification-jobs/$JOB" | job_view)

# 1. Back up.
t0=$(now)
dir=$(scripts/backup.sh --out "backups/drill-$(date -u +%Y%m%dT%H%M%SZ)" | tail -n 1)
t1=$(now)
cas_objects=$(sed -n 's/.*"objects":\([0-9]*\).*/\1/p' "$dir/manifest.json")

# 2. Destroy: the metadata database and the data volume are lost.
$COMPOSE stop api worker
$COMPOSE exec -T postgres psql -U contractlens -d postgres -v ON_ERROR_STOP=1 -c "DROP DATABASE contractlens WITH (FORCE)"
$COMPOSE run --rm --no-deps -T --entrypoint sh api -c 'find /var/lib/contractlens -mindepth 1 -maxdepth 1 -exec rm -rf {} +'

# 3. Restore; RTO here = from the start of the restore until the API serves the job again.
t2=$(now)
scripts/backup.sh --restore "$dir" --yes
wait_healthy
job_after=$(api GET "/v1/verification-jobs/$JOB" | job_view)
t3=$(now)

# 4. Checks: bundle replay, CAS digests of every object in the manifest.
replay_valid=$(api POST "/v1/bundles/$BUNDLE/verify" '{"replay":true}' | field valid)
cas_bad=$(python3 -c 'import json,sys; print("\n".join(d[7:] for d in json.load(open(sys.argv[1]))["cas"]["digests"]))' "$dir/manifest.json" \
  | tr -d '\r' | $COMPOSE run --rm --no-deps -T --entrypoint sh api -c 'bad=0; while read -r h; do [ -z "$h" ] && continue; [ "$(sha256sum "/var/lib/contractlens/cas/$h" 2>/dev/null | cut -d" " -f1)" = "$h" ] || bad=$((bad+1)); done; echo $bad')

jobs_match=false; [ "$job_before" = "$job_after" ] && jobs_match=true
ok=false
[ "$jobs_match" = true ] && [ "$replay_valid" = true ] && [ "$cas_bad" = 0 ] && ok=true
python3 - "$REPORT" "$started" "$dir" "$t0" "$t1" "$t2" "$t3" "${cas_objects:-0}" "$cas_bad" "$jobs_match" "$replay_valid" "$ok" <<'PY'
import json, sys
a = sys.argv
json.dump({
    "drill": "compose-team",
    "startedAt": a[2],
    "backupDir": a[3],
    "backupSeconds": round(float(a[5]) - float(a[4]), 3),
    "restoreSeconds": round(float(a[7]) - float(a[6]), 3),
    "casObjects": int(a[8]),
    "casObjectsInvalid": int(a[9]),
    "jobsMatch": a[10] == "true",
    "bundleReplayValid": a[11] == "true",
    "ok": a[12] == "true",
    "note": "measured in this run on this machine; not a certified RPO/RTO",
}, open(a[1], "w"), indent=2)
PY
cat "$REPORT"
[ "$ok" = true ]
