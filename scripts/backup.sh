#!/usr/bin/env sh
# Back up and restore the team stack: PostgreSQL metadata, the filesystem CAS, and the
# deployment configuration (CL-NFR-21, CL-FR-38). Runbook: docs/operations/backup.md.
#
#   scripts/backup.sh [--out DIR] [--encrypt age:RECIPIENT|gpg:RECIPIENT]
#   scripts/backup.sh --verify DIR [--identity FILE]
#   scripts/backup.sh --restore DIR [--identity FILE] [--yes]
#
# Modes (CONTRACTLENS_BACKUP_MODE):
#   compose (default)  run from the repository root while the Compose stack is up; the tools
#                      run inside the postgres and api containers.
#   direct             run inside a backup container or job that has the PostgreSQL client
#                      tools (PGHOST, PGUSER, PGPASSWORD or PGPASSFILE, PGDATABASE, or for
#                      backups only the server's CONTRACTLENS_DATABASE_URL_FILE and
#                      CONTRACTLENS_DATABASE_PASSWORD_FILE) and the data volume at
#                      CONTRACTLENS_DATA_DIR (default /var/lib/contractlens).
#
# A backup directory holds metadata.dump (pg_dump -Fc), data.tgz (the data volume: CAS and
# server files), config.tgz (deployment configuration; secret values only when encrypted),
# manifest.json (UTC time, WAL LSN, schema version, CAS object count and digests) and
# SHA256SUMS over everything else. With --encrypt every payload file is encrypted (age or
# gpg) before it is checksummed. Nothing leaves this machine.
#
# Restore verifies the backup completely (checksums, decryption, CAS digests, a trial
# restore into a fresh database) BEFORE it stops or drops anything; it then swaps the
# databases (ALTER DATABASE ... RENAME) and the CAS directory (rename), keeping the previous
# state as contractlens_pre_restore_<time> and <data>/.pre-restore-<time> for rollback.
set -eu

MODE=${CONTRACTLENS_BACKUP_MODE:-compose}
COMPOSE=${CONTRACTLENS_COMPOSE:-docker compose -f deploy/compose/docker-compose.yml}
DB=${PGDATABASE:-contractlens}
DBUSER=${PGUSER:-contractlens}
DATA=${CONTRACTLENS_DATA_DIR:-/var/lib/contractlens}
# Credentials come from the server's secret files.
DBURL=${CONTRACTLENS_DATABASE_URL:-}
[ -n "${CONTRACTLENS_DATABASE_URL_FILE:-}" ] && DBURL=$(cat "$CONTRACTLENS_DATABASE_URL_FILE")
if [ -n "${CONTRACTLENS_DATABASE_PASSWORD_FILE:-}" ]; then
  PGPASSWORD=$(cat "$CONTRACTLENS_DATABASE_PASSWORD_FILE")
  export PGPASSWORD
fi
STAMP=$(date -u +%Y%m%dT%H%M%SZ)

die() { echo "backup: $*" >&2; exit 1; }
log() { echo "backup: $*" >&2; }

# Run a PostgreSQL client tool against the maintenance database or $DB.
pg() {
  if [ "$MODE" = compose ]; then $COMPOSE exec -T postgres "$@"; else "$@"; fi
}
# Connection arguments for DATABASE: the database URL (direct mode, the live database only)
# or user and database name.
conn() {
  if [ "$MODE" = direct ] && [ -n "$DBURL" ] && [ "$1" = "$DB" ]; then
    printf '%s\n' "--dbname=$DBURL"
  else
    printf '%s\n' "--username=$DBUSER" "--dbname=$1"
  fi
}
psql_q() { # psql_q DATABASE SQL -> unaligned single value
  # shellcheck disable=SC2046
  pg psql $(conn "$1") -v ON_ERROR_STOP=1 -At -c "$2"
}
# Run a shell command where the data volume is mounted at $DATA.
datash() {
  if [ "$MODE" = compose ]; then
    $COMPOSE run --rm --no-deps -T --entrypoint sh api -c "$1"
  else
    sh -c "$1"
  fi
}

encrypt() { # encrypt SPEC FILE -> FILE.age|FILE.gpg (removes FILE)
  case "$1" in
    age:*) command -v age >/dev/null || die "age is not installed"
           age -r "${1#age:}" -o "$2.age" "$2" && rm -f "$2" ;;
    gpg:*) command -v gpg >/dev/null || die "gpg is not installed"
           gpg --batch --yes --trust-model always -r "${1#gpg:}" -o "$2.gpg" -e "$2" && rm -f "$2" ;;
    *) die "--encrypt expects age:RECIPIENT or gpg:RECIPIENT" ;;
  esac
}

decrypt_to() { # decrypt_to DIR NAME OUT -> plain copy of DIR/NAME[.age|.gpg] at OUT
  if [ -f "$1/$2" ]; then cp "$1/$2" "$3"
  elif [ -f "$1/$2.age" ]; then
    [ -n "$IDENTITY" ] || die "$2 is age-encrypted: pass --identity FILE"
    age -d -i "$IDENTITY" -o "$3" "$1/$2.age"
  elif [ -f "$1/$2.gpg" ]; then
    gpg --batch --yes -o "$3" -d "$1/$2.gpg"
  else die "$1: $2 missing"; fi
}

# ------------------------------------------------------------------ backup
backup() {
  out=${OUT:-backups/$STAMP}
  [ -e "$out" ] && die "$out exists"
  mkdir -p "$out"
  # Pause CAS collection while the volume is copied: the dump taken first must find every
  # object it references in the archive (the reaper honours the marker for six hours).
  datash "if [ -d '$DATA/cas' ]; then touch '$DATA/cas/.backup-running'; fi"
  trap 'datash "rm -f \"$DATA/cas/.backup-running\"" >/dev/null 2>&1 || true' EXIT
  lsn=$(psql_q "$DB" "SELECT pg_current_wal_lsn()")
  schema=$(psql_q "$DB" "SELECT COALESCE(MAX(version), 0) FROM cl_schema_version" 2>/dev/null || echo 0)
  # shellcheck disable=SC2046
  pg pg_dump $(conn "$DB") -Fc > "$out/metadata.dump"
  datash "tar -C '$DATA' --exclude='./cas/.backup-running' --exclude='./.pre-restore-*' --exclude='./.restore-staging' -czf - ." > "$out/data.tgz"
  datash "rm -f '$DATA/cas/.backup-running'"
  trap - EXIT
  # CAS digests from the archive itself: object names are their SHA-256 (hex).
  tar -tzf "$out/data.tgz" | sed -n 's#^\./cas/\([0-9a-f]\{64\}\)$#\1#p' | sort > "$out/cas.list"
  count=$(wc -l < "$out/cas.list" | tr -d ' ')
  config_tgz "$out"
  {
    printf '{"format":"contractlens-backup/1","createdAt":"%s","walLsn":"%s","schemaVersion":%s,' \
      "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$lsn" "${schema:-0}"
    printf '"encrypted":%s,"cas":{"kind":"%s","objects":%s,"digests":[' "$([ -n "$ENCRYPT" ] && echo true || echo false)" "${CONTRACTLENS_CAS_KIND:-fs}" "$count"
    printf '%s' "$(sed 's/.*/"sha256:&"/' "$out/cas.list" | paste -sd, -)"
    printf ']}}\n'
  } > "$out/manifest.json"
  rm -f "$out/cas.list"
  if [ -n "$ENCRYPT" ]; then
    for f in metadata.dump data.tgz config.tgz; do encrypt "$ENCRYPT" "$out/$f"; done
  fi
  ( cd "$out" && for f in *; do [ "$f" = SHA256SUMS ] || sha256sum -- "$f" || exit 1; done > SHA256SUMS )
  # Freshness metric for the monitoring stack (textfile collector), if configured.
  if [ -n "${CONTRACTLENS_BACKUP_METRICS_FILE:-}" ]; then
    printf '# TYPE contractlens_backup_last_success_timestamp_seconds gauge\ncontractlens_backup_last_success_timestamp_seconds %s\n' \
      "$(date -u +%s)" > "$CONTRACTLENS_BACKUP_METRICS_FILE.tmp" \
      && mv "$CONTRACTLENS_BACKUP_METRICS_FILE.tmp" "$CONTRACTLENS_BACKUP_METRICS_FILE"
  fi
  log "written to $out ($count CAS objects, LSN $lsn)"
  echo "$out"
}

# Deployment configuration. The secret files of the Compose stack are included only when the
# backup is encrypted; otherwise only their names are recorded (secret-refs.txt).
SECRET_FILES=".env .pg_password .api_tokens .signing_key .ai_token .ai_key .s3_config .s3_credentials"
config_tgz() {
  cfg=$(mktemp -d)
  mkdir -p "$cfg/config"
  for f in deploy/compose/docker-compose.yml ${CONTRACTLENS_SERVER_CONFIG:-}; do
    [ -f "$f" ] && cp "$f" "$cfg/config/" || true
  done
  {
    echo "# Secrets this deployment needs (names and sources, not values)."
    for f in $SECRET_FILES; do [ -f "deploy/compose/$f" ] && echo "compose: deploy/compose/$f" || true; done
    echo "helm: Secret \${existingSecret} (secretKeys); signingKeySecret; oidc.jwksSecret; webhooks.secretSecret;"
    echo "helm: webhooks.secretsDirSecret; tls.certSecret; aiWorker.tokenSecret; aiWorker.keySecret; cas.s3.credentialsSecret"
  } > "$cfg/config/secret-refs.txt"
  if [ -n "$ENCRYPT" ]; then
    for f in $SECRET_FILES; do
      [ -f "deploy/compose/$f" ] && cp "deploy/compose/$f" "$cfg/config/" || true
    done
  fi
  tar -C "$cfg" -czf "$1/config.tgz" config
  rm -rf "$cfg"
}

# ------------------------------------------------------------------ verify
# verify DIR STAGE: checksums, decryption, archive and CAS digests; leaves plain copies of
# metadata.dump and an extracted data tree in STAGE.
verify() {
  dir=$1; stage=$2
  [ -f "$dir/SHA256SUMS" ] && [ -f "$dir/manifest.json" ] || die "$dir: not a backup (SHA256SUMS, manifest.json)"
  # No --quiet: BusyBox (the Alpine backup images) lacks it; print only the failing lines.
  sums=$(cd "$dir" && sha256sum -c SHA256SUMS 2>&1) || { printf '%s\n' "$sums" | grep -v ': OK$' >&2; die "$dir: checksum mismatch"; }
  decrypt_to "$dir" metadata.dump "$stage/metadata.dump"
  decrypt_to "$dir" data.tgz "$stage/data.tgz"
  mkdir -p "$stage/data"
  tar -C "$stage/data" -xzf "$stage/data.tgz"
  rm -f "$stage/data.tgz"
  bad=0; n=0
  if [ -d "$stage/data/cas" ]; then
    for f in "$stage"/data/cas/*; do
      [ -f "$f" ] || continue
      name=$(basename "$f")
      case "$name" in *.tmp|.*) continue ;; esac
      n=$((n + 1))
      [ "$(sha256sum "$f" | cut -d' ' -f1)" = "$name" ] || { echo "corrupt CAS object $name" >&2; bad=$((bad + 1)); }
    done
  fi
  want=$(sed -n 's/.*"objects":\([0-9]*\).*/\1/p' "$dir/manifest.json")
  [ "$bad" -eq 0 ] || die "$bad CAS objects do not match their digest"
  [ "$n" = "$want" ] || die "CAS has $n objects, the manifest lists $want"
  log "verified $dir ($n CAS objects)"
}

# ------------------------------------------------------------------ restore
restore() {
  dir=$1
  stage=$(mktemp -d)
  trap 'rm -rf "$stage"' EXIT
  # 1. Verify everything while the running system is untouched.
  verify "$dir" "$stage"
  # 2. Trial restore into a fresh database; the live one is not touched.
  psql_q postgres "DROP DATABASE IF EXISTS contractlens_restore WITH (FORCE)" >/dev/null
  psql_q postgres "CREATE DATABASE contractlens_restore OWNER $DBUSER" >/dev/null
  pg pg_restore -U "$DBUSER" -d contractlens_restore --no-owner --exit-on-error < "$stage/metadata.dump"
  objects=$(psql_q contractlens_restore "SELECT COUNT(*) FROM cl_objects")
  log "trial restore holds $objects documents"
  # 3. Stage the CAS and server files next to the live data (same volume: renames are atomic).
  tar -C "$stage/data" -czf - . \
    | datash "rm -rf '$DATA/.restore-staging' && mkdir -p '$DATA/.restore-staging' && tar -C '$DATA/.restore-staging' -xzf -"
  if [ "$YES" != 1 ]; then
    printf 'backup verified. Stop the server, swap database %s and the data volume? [y/N] ' "$DB" >&2
    read -r answer
    [ "$answer" = y ] || [ "$answer" = Y ] || die "aborted; staged copies left in contractlens_restore and $DATA/.restore-staging"
  fi
  # 4. Swap. The previous state is kept for rollback.
  [ "$MODE" = compose ] && $COMPOSE stop api worker
  kept="no previous database"
  pre_db=contractlens_pre_restore_$(printf %s "$STAMP" | tr 'A-Z' 'a-z')  # unquoted identifiers fold to lower case
  if [ "$(psql_q postgres "SELECT COUNT(*) FROM pg_database WHERE datname = '$DB'")" = 1 ]; then
    psql_q postgres "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = '$DB' AND pid <> pg_backend_pid()" >/dev/null
    psql_q postgres "ALTER DATABASE $DB RENAME TO $pre_db" >/dev/null
    kept="database $pre_db"
  fi
  psql_q postgres "ALTER DATABASE contractlens_restore RENAME TO $DB" >/dev/null
  datash "set -e; cd '$DATA'; mkdir '.pre-restore-$STAMP'; for e in \$(ls -A | grep -v -e '^\\.pre-restore-' -e '^\\.restore-staging\$'); do mv \"\$e\" '.pre-restore-$STAMP/'; done; for e in \$(ls -A .restore-staging); do mv \".restore-staging/\$e\" .; done; rmdir .restore-staging"
  [ "$MODE" = compose ] && $COMPOSE start api worker
  log "restored from $dir"
  log "previous state kept: $kept, $DATA/.pre-restore-$STAMP"
  log "drop them once the restore is confirmed (docs/operations/backup.md, Restore)"
}

OUT=""; ENCRYPT=""; IDENTITY=""; YES=0; ACTION=backup; TARGET=""
while [ $# -gt 0 ]; do
  case "$1" in
    --out) OUT=$2; shift 2 ;;
    --encrypt) ENCRYPT=$2; shift 2 ;;
    --identity) IDENTITY=$2; shift 2 ;;
    --verify) ACTION=verify; TARGET=$2; shift 2 ;;
    --restore) ACTION=restore; TARGET=$2; shift 2 ;;
    --yes) YES=1; shift ;;
    *) OUT=$1; shift ;;  # compatibility: scripts/backup.sh <out-dir>
  esac
done
case "$ACTION" in
  backup) backup ;;
  verify) s=$(mktemp -d); verify "$TARGET" "$s"; rm -rf "$s" ;;
  restore) restore "$TARGET" ;;
esac
