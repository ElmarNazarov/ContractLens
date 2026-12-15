#!/usr/bin/env bash
# Negative controls for deny.toml (CL-NFR-20): the repository policy must reject a copyleft-only crate
# and a dependency with a known RustSec advisory. Runs in the supply-chain CI job and `just supply-chain`.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

mkcrate() { # dir name license deps
  mkdir -p "$1/src"
  printf '[package]\nname = "%s"\nversion = "0.1.0"\nedition = "2021"\nlicense = "%s"\npublish = false\n\n[dependencies]\n%s\n' "$2" "$3" "$4" > "$1/Cargo.toml"
  echo "" > "$1/src/lib.rs"
}

expect_fail() { # label dir check
  if (cd "$2" && cargo deny --log-level error check --config "$ROOT/deny.toml" "$3" >"$work/$1.log" 2>&1); then
    echo "FAIL: deny.toml accepted $1"; cat "$work/$1.log"; exit 1
  fi
  echo "ok: deny.toml rejects $1"
}

# 1. A GPL-only dependency (a local path crate, no network needed for the license check).
mkcrate "$work/gpl/dep" gpl-dep "GPL-3.0-only" ""
mkcrate "$work/gpl" probe "Apache-2.0" 'gpl-dep = { path = "dep" }'
(cd "$work/gpl" && cargo generate-lockfile -q)
expect_fail "a GPL-3.0-only crate" "$work/gpl" licenses

# 2. A registry dependency pinned to a version with a RustSec advisory (time 0.1.45, RUSTSEC-2020-0071).
mkcrate "$work/vuln" probe "Apache-2.0" 'time = "=0.1.45"'
(cd "$work/vuln" && cargo generate-lockfile -q)
expect_fail "a crate with a RustSec advisory" "$work/vuln" advisories

# 3. The repository itself passes.
(cd "$ROOT" && cargo deny --log-level error check)
echo "ok: the workspace passes deny.toml"
