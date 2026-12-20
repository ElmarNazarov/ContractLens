#!/usr/bin/env bash
# Build the Python packages (SDK, MCP server, AI worker) and the TypeScript SDK as release
# files, then install each one in a clean directory and load it (CL-FR-33, CL-FR-39). Publishes nothing.
# Usage: scripts/release/build-packages.sh OUT_DIR      needs uv 0.14.0, node >= 20 and npm
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
mkdir -p "${1:?usage: build-packages.sh OUT_DIR}"
OUT="$(cd "$1" && pwd)"
uv="${UV:-uv}"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

# Build from copies: the license files are added and the checkout stays clean.
legal=("$ROOT/LICENSE")
[ ! -f "$ROOT/NOTICE" ] || legal+=("$ROOT/NOTICE")
for pkg in sdk/python integrations/mcp services/ai-worker; do
  src="$work/$(basename "$pkg")-$(basename "$(dirname "$pkg")")"
  cp -R "$ROOT/$pkg" "$src"
  cp "${legal[@]}" "$src/"
  "$uv" build --no-sources --build-constraints "$ROOT/scripts/release/build-constraints.txt" --out-dir "$OUT" "$src"
done
rm -f "$OUT/.gitignore"

mkdir "$work/npm"
cp -R "$ROOT/sdk/typescript/src" "$ROOT"/sdk/typescript/*.json "${legal[@]}" "$work/npm/"
(cd "$work/npm" && npm ci --no-audit --no-fund && npm run build && npm pack --pack-destination "$OUT")

"$uv" venv "$work/venv"
"$uv" pip install --python "$work/venv" "$OUT"/*.whl
venv_python="$work/venv/bin/python"
"$venv_python" -c 'import contractlens, contractlens_ai.app, contractlens_mcp.server; print("ok   python packages import")'
mkdir "$work/app"
(cd "$work/app" && npm init -y >/dev/null && npm install --no-audit --no-fund "$OUT"/*.tgz >/dev/null \
  && node --input-type=module -e 'const m = await import("@contractlens/sdk"); if (!Object.keys(m).length) process.exit(1); console.log("ok   @contractlens/sdk imports")')
ls -l "$OUT"
