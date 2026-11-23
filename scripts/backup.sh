#!/usr/bin/env sh
# Back up the Compose team stack: PostgreSQL metadata and the content-addressed store.
# Usage: scripts/backup.sh [out-dir]          restore: scripts/backup.sh --restore <dir>
# Run from the repository root while the stack is up. Nothing leaves this machine.
set -eu
COMPOSE="docker compose -f deploy/compose/docker-compose.yml"
if [ "${1:-}" = "--restore" ]; then
  dir=${2:?usage: scripts/backup.sh --restore <dir>}
  $COMPOSE stop api worker
  $COMPOSE exec -T postgres psql -U contractlens -d postgres -c "DROP DATABASE IF EXISTS contractlens WITH (FORCE)" -c "CREATE DATABASE contractlens OWNER contractlens"
  $COMPOSE exec -T postgres pg_restore -U contractlens -d contractlens --no-owner < "$dir/contractlens.dump"
  $COMPOSE run --rm --no-deps -T --entrypoint sh api -c "rm -rf /var/lib/contractlens/* && tar -C /var/lib/contractlens -xzf -" < "$dir/data.tgz"
  $COMPOSE start api worker
  echo "restored from $dir"
  exit 0
fi
out=${1:-backups/$(date -u +%Y%m%dT%H%M%SZ)}
mkdir -p "$out"
$COMPOSE exec -T postgres pg_dump -U contractlens -d contractlens -Fc > "$out/contractlens.dump"
$COMPOSE run --rm --no-deps -T --entrypoint sh api -c "tar -C /var/lib/contractlens -czf - ." > "$out/data.tgz"
( cd "$out" && sha256sum contractlens.dump data.tgz > SHA256SUMS )
echo "backup written to $out"
