#!/usr/bin/env bash
# Source SBOMs (CL-NFR-20; spec §6 "CycloneDX or SPDX SBOM", §14 release checklist).
# Usage: scripts/ops/sbom.sh [OUT_DIR]   (default target/sbom)
# Writes CycloneDX JSON for the Rust workspace (cargo-cyclonedx, one file per crate), the locked Python
# workspace (uv export), the TypeScript SDK (npm sbom) and the web UI (syft on pnpm-lock.yaml, development
# dependencies included; pnpm 10 has no SBOM command), plus SPDX JSON for the last two, then checks that every
# file parses and that the Rust SBOMs list every registry crate in Cargo.lock. Image SBOMs come
# from syft in the CI `deploy` job and the release workflow. Needs cargo-cyclonedx 0.5.10, uv 0.14.0 and
# npm >= 10 (`npm sbom`) and syft 1.58.0.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
OUT="${1:-$ROOT/target/sbom}"
mkdir -p "$OUT"
OUT="$(cd "$OUT" && pwd)"
cd "$ROOT"

# --target all: platform-specific crates (Windows, macOS, WASM) in Cargo.lock are part of the SBOM too.
cargo cyclonedx --format json --all-features --target all --override-filename contractlens.cdx
find crates plugins -name contractlens.cdx.json -not -path "*/target/*" | while read -r f; do
  crate="$(basename "$(dirname "$f")")"
  mv "$f" "$OUT/rust-$crate.cdx.json"
done

uv="${UV:-uv}"
"$uv" export --frozen --format cyclonedx1.5 --all-groups -q -o "$OUT/python.cdx.json"

(cd sdk/typescript && npm sbom --package-lock-only --omit=dev --sbom-format cyclonedx > "$OUT/npm-sdk-typescript.cdx.json")
(cd sdk/typescript && npm sbom --package-lock-only --omit=dev --sbom-format spdx > "$OUT/npm-sdk-typescript.spdx.json")
syft scan file:web/pnpm-lock.yaml --source-name contractlens-web -q -o "cyclonedx-json=$OUT/npm-web.cdx.json" -o "spdx-json=$OUT/npm-web.spdx.json"

# Crates built into the artifacts; dev-dependencies (tests only) are not shipped and not in the SBOM.
shipped=$(mktemp); trap 'rm -f "$shipped"' EXIT
cargo tree --locked --workspace -e normal,build --target all --all-features --prefix none --format "{p}" > "$shipped"
python3 .github/scripts/check_sbom.py --cargo-lock Cargo.lock --shipped "$shipped" "$OUT"/*.json
