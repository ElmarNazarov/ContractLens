#!/usr/bin/env bash
# Documentation smoke (spec §17.4 "docs command smoke", §18 "README walkthrough runs"; CL-NFR-22).
#
#   scripts/docs-smoke.sh --bin-dir DIR   offline: relative links and anchors resolve; every
#                                         `<!-- smoke -->` block of README.md, CONTRIBUTING.md and
#                                         docs/guides/*.md runs with DIR on PATH; docs/reference/cli.md
#                                         matches DIR/contractlens --help
#   scripts/docs-smoke.sh --links-only    only the offline link check (no binaries needed)
#   scripts/docs-smoke.sh --compose       Compose team stack from this checkout: init secrets, up,
#                                         health, one verification job through the API, a job whose worker is
#                                         killed and that another worker finishes, down -v
#
# Needs python3 and bash; --compose needs Docker with the compose plugin and refuses to touch an
# existing deploy/compose/.env.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
PY="${PYTHON:-python3}"
mode="docs" bin_dir=""
while [ $# -gt 0 ]; do
  case "$1" in
    --bin-dir) bin_dir="$2"; shift 2 ;;
    --links-only) mode="links"; shift ;;
    --compose) mode="compose"; shift ;;
    *) sed -n '2,13p' "$0" >&2; exit 2 ;;
  esac
done

case "$mode" in
  links)
    "$PY" scripts/docs_smoke.py links ;;
  docs)
    [ -n "$bin_dir" ] || { echo "docs-smoke: --bin-dir is required (directory with contractlens)" >&2; exit 2; }
    "$PY" scripts/docs_smoke.py links
    "$PY" scripts/docs_smoke.py blocks --bin-dir "$bin_dir"
    exe="$bin_dir/contractlens"; [ -x "$exe" ] || exe="$bin_dir/contractlens.exe"
    "$PY" scripts/gen-cli-reference.py --bin "$exe" --check ;;
  compose)
    compose_dir="$ROOT/deploy/compose"
    [ ! -e "$compose_dir/.env" ] || { echo "docs-smoke: $compose_dir/.env exists; not touching local secrets" >&2; exit 2; }
    dc() { docker compose -p contractlens-smoke -f "$compose_dir/docker-compose.yml" "$@"; }
    cleanup() { dc down -v --remove-orphans >/dev/null 2>&1 || true; rm -f "$compose_dir/.env" "$compose_dir/.pg_password"; }
    trap cleanup EXIT
    token="$(sh "$compose_dir/init.sh" | sed -n 's/^API token (store it now, it is not saved): //p')"
    [ -n "$token" ] || { echo "docs-smoke: init.sh printed no token" >&2; exit 1; }
    dc up -d --build --wait --wait-timeout 600
    "$PY" scripts/ops/compose_smoke.py --url http://127.0.0.1:8080 --token "$token" || { dc logs --tail 80; exit 1; }
    "$PY" scripts/ops/worker_crash.py --url http://127.0.0.1:8080 --token "$token" -- \
      docker compose -p contractlens-smoke -f "$compose_dir/docker-compose.yml" || { dc logs --tail 80; exit 1; }
    echo "COMPOSE SMOKE PASSED" ;;
esac
