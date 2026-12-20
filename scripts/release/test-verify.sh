#!/usr/bin/env bash
# Tests for scripts/release/verify.sh with a locally generated cosign key (no network, no Sigstore):
# a correctly signed sample release verifies; a tampered archive, a tampered checksum list, an unlisted
# archive or package, a wrong key, a missing bundle and a runtime that does not match its digest are each
# rejected.
# Needs cosign v3 (supply-chain CI job, `just release-verify-test`).
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
VERIFY="$HERE/verify.sh"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
cd "$work"
export COSIGN_PASSWORD=""
cosign generate-key-pair --output-key-prefix good >/dev/null 2>&1
cosign generate-key-pair --output-key-prefix other >/dev/null 2>&1
# A signing config without Fulcio, Rekor or TSA services: sign with the local key, fully offline.
cosign signing-config create --out "$work/offline-signing-config.json" >/dev/null

sign() { # sign DIR: write SHA256SUMS and its bundle with the good key, offline
  (cd "$1" && sha256sum -- *.tar.gz > SHA256SUMS && \
    cosign sign-blob --yes --key "$work/good.key" --signing-config "$work/offline-signing-config.json" \
      --bundle SHA256SUMS.sigstore.json SHA256SUMS >/dev/null 2>&1)
}
sample() { # sample DIR [runtime-content]
  mkdir -p "$1/stage/contractlens-v0-x86_64-linux"
  s="$1/stage/contractlens-v0-x86_64-linux"
  printf 'binary' > "$s/contractlens"
  printf 'wasm-runtime' > "$s/contractlens_runtime.wasm"
  echo "$(printf '%s' "${2:-wasm-runtime}" | sha256sum | cut -d' ' -f1)  contractlens_runtime.wasm" > "$s/RUNTIME_SHA256"
  tar -czf "$1/contractlens-v0-x86_64-linux.tar.gz" -C "$1/stage" contractlens-v0-x86_64-linux
  printf 'sbom' > "$1/sbom.json" && tar -czf "$1/sbom.tar.gz" -C "$1" sbom.json && rm "$1/sbom.json"
  rm -rf "$1/stage"
  sign "$1"
}
pass=0
expect() { # expect <0|1> <label> <dir> <reason substring or -> [key] [verify option]
  if bash "$VERIFY" "$3" --key "${5:-$work/good.pub}" ${6:+"$6"} >"$work/out" 2>&1; then got=0; else got=$?; fi
  if [ "$got" = "$1" ] && { [ "$4" = "-" ] || grep -qF -- "$4" "$work/out"; }; then
    echo "ok   $2"; pass=$((pass + 1))
  else
    echo "FAIL $2 (exit $got, want $1, reason '$4')"; cat "$work/out"; exit 1
  fi
}

sample good;                                  expect 0 "signed sample release verifies" good -
sample tar;  printf 'x' >> tar/sbom.tar.gz;   expect 1 "tampered archive is rejected" tar "does not match its SHA256SUMS entry"
sample sums; sed -i 's/^./0/' sums/SHA256SUMS; expect 1 "tampered SHA256SUMS is rejected (signature)" sums "signature does not verify"
sample extra; cp extra/sbom.tar.gz extra/unlisted.tar.gz; expect 1 "archive missing from SHA256SUMS is rejected" extra "is not covered by SHA256SUMS"
sample wheel; printf 'x' > wheel/contractlens-0-py3-none-any.whl; expect 1 "package missing from SHA256SUMS is rejected" wheel "is not covered by SHA256SUMS"
sample noimg; expect 1 "--images without images.txt is rejected" noimg "images.txt missing" "" --images
sample key;                                   expect 1 "signature from another key is rejected" key "signature does not verify" "$work/other.pub"
sample nob;  rm nob/SHA256SUMS.sigstore.json; expect 1 "missing signature bundle is rejected" nob "signature bundle) missing"
sample rt other-runtime;                      expect 1 "runtime that does not match RUNTIME_SHA256 is rejected" rt "does not match RUNTIME_SHA256"
if bash "$VERIFY" good >/dev/null 2>&1; then echo "FAIL verify without a trust root must be a usage error"; exit 1; fi
echo "ok   verify without --key or identity is a usage error"
echo "$((pass + 1)) release verification tests passed"
