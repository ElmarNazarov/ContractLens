#!/bin/sh
# Scheduled backups of the Compose `backup` profile (CL-NFR-21): scripts/backup.sh in direct
# mode every CONTRACTLENS_BACKUP_INTERVAL seconds (default 900), keeping the newest
# CONTRACTLENS_BACKUP_KEEP backups (default 96, one day); older ones expire by rotation.
# A failed run is logged and retried at the next interval; the freshness metric
# contractlens_backup_last_success_timestamp_seconds is written only on success.
set -eu
umask 077
printf '%s:5432:*:%s:%s\n' "${PGHOST:-postgres}" "${PGUSER:-contractlens}" "$(cat /run/secrets/pg_password)" > /tmp/pgpass
export PGPASSFILE=/tmp/pgpass
interval=${CONTRACTLENS_BACKUP_INTERVAL:-900}
keep=${CONTRACTLENS_BACKUP_KEEP:-96}
mkdir -p /backups/metrics
while :; do
  start=$(date +%s)
  if sh /backup/backup.sh --out "/backups/$(date -u +%Y%m%dT%H%M%SZ)" ${CONTRACTLENS_BACKUP_ENCRYPT:+--encrypt "$CONTRACTLENS_BACKUP_ENCRYPT"}; then
    ls -1d /backups/2*/ 2>/dev/null | sort -r | tail -n +"$((keep + 1))" | xargs -r rm -rf
  else
    echo "backup-loop: backup failed; next attempt in ${interval}s" >&2
  fi
  left=$((interval - ($(date +%s) - start)))
  [ "$left" -lt 60 ] && left=60
  sleep "$left"
done
