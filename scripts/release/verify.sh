#!/usr/bin/env bash
# Verify a downloaded ContractLens release before installing it (spec §14, §17.4; CL-NFR-20).
#
# Usage:
#   scripts/release/verify.sh DIR --certificate-identity ID --certificate-oidc-issuer URL [--repo OWNER/REPO] [--images]
#   scripts/release/verify.sh DIR --key cosign.pub [--images]
#
# DIR holds all release assets: archives, packages, the Helm chart, image digests, SHA256SUMS and
# SHA256SUMS.sigstore.json.
#  1. SHA256SUMS carries a valid Sigstore signature: keyless (the release workflow identity and the
#     GitHub OIDC issuer) or a maintainer public key;
#  2. every asset matches its SHA256SUMS line and no archive, package (*.tar.gz, *.tgz, *.whl, *.zip) or
#     image list (*.txt, *.yaml) in DIR is missing from SHA256SUMS;
#  3. every binary archive ships the runtime digest it was built for, and the runtime matches it;
#  4. with --repo, each asset's GitHub build-provenance attestation verifies (needs `gh`);
#  5. with --images, each container image of images.txt is signed by the same identity or key and carries
#     a signed CycloneDX SBOM (contacts the registry).
# Exit 0 only when every check passes; any failure prints the reason and exits 1 (2 for usage).
set -euo pipefail
usage() { sed -n '2,19p' "$0" >&2; exit 2; }
[ $# -ge 1 ] || usage
DIR="$1"; shift
KEY="" IDENTITY="" ISSUER="" REPO="" IMAGES=0
while [ $# -gt 0 ]; do
  case "$1" in
    --key) KEY="$2"; shift 2 ;;
    --certificate-identity) IDENTITY="$2"; shift 2 ;;
    --certificate-oidc-issuer) ISSUER="$2"; shift 2 ;;
    --repo) REPO="$2"; shift 2 ;;
    --images) IMAGES=1; shift ;;
    *) usage ;;
  esac
done
if [ -z "$KEY" ] && { [ -z "$IDENTITY" ] || [ -z "$ISSUER" ]; }; then
  echo "verify: give --key, or both --certificate-identity and --certificate-oidc-issuer" >&2; exit 2
fi
fail() { echo "FAIL: $*" >&2; exit 1; }
sha256() { if command -v sha256sum >/dev/null; then sha256sum "$1" | cut -d' ' -f1; else shasum -a 256 "$1" | cut -d' ' -f1; fi; }

cd "$DIR"
[ -f SHA256SUMS ] || fail "SHA256SUMS missing"
[ -f SHA256SUMS.sigstore.json ] || fail "SHA256SUMS.sigstore.json (signature bundle) missing"

# 1. Signature over the checksum list.
# A key-signed bundle is checked against the key only (--rekor-threshold=0: no transparency-log entry
# is required); a keyless bundle must carry the workflow identity, the GitHub issuer and a log entry.
err="$(mktemp)"
if [ -n "$KEY" ]; then
  cosign verify-blob --key "$KEY" --bundle SHA256SUMS.sigstore.json --rekor-threshold=0 SHA256SUMS >/dev/null 2>"$err" \
    || { cat "$err" >&2; rm -f "$err"; fail "SHA256SUMS signature does not verify with $KEY"; }
else
  cosign verify-blob --bundle SHA256SUMS.sigstore.json --certificate-identity "$IDENTITY" \
    --certificate-oidc-issuer "$ISSUER" SHA256SUMS >/dev/null 2>"$err" \
    || { cat "$err" >&2; rm -f "$err"; fail "SHA256SUMS signature does not verify for $IDENTITY"; }
fi
rm -f "$err"
echo "ok   SHA256SUMS signature"

# 2. Checksums: every listed file matches, every archive is listed, no path tricks.
listed=0
while read -r sum name; do
  [ -n "$sum" ] || continue
  name="${name#\*}"
  case "$name" in */*|..*|"") fail "SHA256SUMS lists an unexpected path '$name'" ;; esac
  [ -f "$name" ] || fail "$name is listed in SHA256SUMS but missing"
  [ "$(sha256 "$name")" = "$sum" ] || fail "$name does not match its SHA256SUMS entry"
  listed=$((listed + 1))
done < SHA256SUMS
[ "$listed" -gt 0 ] || fail "SHA256SUMS is empty"
for f in *.tar.gz *.tgz *.whl *.zip *.txt *.yaml; do
  [ -e "$f" ] || continue
  awk -v f="$f" '{ n = $0; sub(/^[0-9a-f]+ [ *]/, "", n); if (n == f) found = 1 } END { exit !found }' SHA256SUMS \
    || fail "$f is not covered by SHA256SUMS"
done
echo "ok   $listed checksum(s)"

# 3. Runtime digest shipped with each binary archive.
for f in *.tar.gz; do
  [ -e "$f" ] || continue
  if tar -tzf "$f" | grep -q '/RUNTIME_SHA256$'; then
    work="$(mktemp -d)"
    tar -xzf "$f" -C "$work"
    d="$(dirname "$(find "$work" -name RUNTIME_SHA256 | head -1)")"
    want="$(cut -d' ' -f1 "$d/RUNTIME_SHA256")"
    [ "$(sha256 "$d/contractlens_runtime.wasm")" = "$want" ] || { rm -rf "$work"; fail "$f: contractlens_runtime.wasm does not match RUNTIME_SHA256"; }
    rm -rf "$work"
    echo "ok   $f runtime digest $want"
  fi
done

# 4. Build provenance (GitHub artifact attestations).
if [ -n "$REPO" ]; then
  for f in *.tar.gz *.tgz *.whl *.zip; do
    [ -e "$f" ] || continue
    gh attestation verify "$f" --repo "$REPO" >/dev/null || fail "$f: build provenance does not verify for $REPO"
    echo "ok   $f provenance"
  done
fi

# 5. Container images, by the digests of the (already verified) images.txt.
if [ "$IMAGES" = 1 ]; then
  [ -s images.txt ] || fail "images.txt missing"
  if [ -n "$KEY" ]; then
    trust=(--key "$KEY" --insecure-ignore-tlog=true)
  else
    trust=(--certificate-identity "$IDENTITY" --certificate-oidc-issuer "$ISSUER")
  fi
  while read -r ref; do
    case "$ref" in *@sha256:*) ;; *) fail "images.txt: '$ref' is not pinned by digest" ;; esac
    cosign verify "${trust[@]}" "$ref" </dev/null >/dev/null 2>&1 || fail "$ref: image signature does not verify"
    cosign verify-attestation "${trust[@]}" --type cyclonedx "$ref" </dev/null >/dev/null 2>&1 || fail "$ref: SBOM attestation does not verify"
    echo "ok   $ref signature and SBOM"
  done < images.txt
fi
echo "RELEASE VERIFIED"
