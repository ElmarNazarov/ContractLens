#!/usr/bin/env bash
# Source SBOMs (CL-NFR-20; spec §6 "CycloneDX or SPDX SBOM", §14 release checklist).
# Usage: scripts/ops/sbom.sh [OUT_DIR]   (default target/sbom)
# Writes CycloneDX JSON for the Rust workspace (cargo-cyclonedx, one file per crate), the locked Python
# workspace (uv export) and both npm packages, plus SPDX JSON for the npm packages, then checks that
# every file parses and that the Rust SBOMs list every registry crate in Cargo.lock. Image SBOMs come
# from syft in the CI `deploy` job and the release workflow. Needs cargo-cyclonedx 0.5.10, uv 0.14.0 and
# npm >= 10 (`npm sbom`).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
OUT="${1:-$ROOT/target/sbom}"
mkdir -p "$OUT"
OUT="$(cd "$OUT" && pwd)"
cd "$ROOT"

# --target all: platform-specific crates (Windows, macOS, WASM) in Cargo.lock are part of the SBOM too.
cargo cyclonedx --format json --all-features --target all --override-filename contractlens.cdx
for f in $(find crates plugins -name contractlens.cdx.json -not -path "*/target/*"); do
  crate="$(basename "$(dirname "$f")")"
  mv "$f" "$OUT/rust-$crate.cdx.json"
done

uv="${UV:-uv}"
"$uv" export --frozen --format cyclonedx1.5 --all-groups -q -o "$OUT/python.cdx.json"

for pkg in web sdk/typescript; do
  name="$(echo "$pkg" | tr '/' '-')"
  (cd "$pkg" && npm sbom --package-lock-only --omit=dev --sbom-format cyclonedx > "$OUT/npm-$name.cdx.json")
  (cd "$pkg" && npm sbom --package-lock-only --omit=dev --sbom-format spdx > "$OUT/npm-$name.spdx.json")
done

python3 .github/scripts/check_sbom.py --cargo-lock Cargo.lock "$OUT"/*.json
