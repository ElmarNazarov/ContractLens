#!/usr/bin/env bash
# Last step of a release, shared by the dry run and the publish job (CL-FR-39, CL-NFR-20; spec §17.4):
# push the images, package the Helm chart with their digests, write SHA256SUMS, sign, then verify the
# result with scripts/release/verify.sh.
#
# Usage: scripts/release/assemble.sh DIST REGISTRY VERSION SBOM_DIR [--key KEY_PREFIX --signing-config FILE]
#
#   DIST       directory with the release files; images.txt, values-images.yaml, the chart, SHA256SUMS and
#              the signature bundle are added
#   REGISTRY   image prefix, for example ghcr.io/owner/contractlens; `docker login` is done by the caller
#   SBOM_DIR   image-<name>.cdx.json of every image, attached to it as a signed attestation
#   --key      sign with KEY_PREFIX.key and verify with KEY_PREFIX.pub (dry run, offline). Without it the
#              signature is keyless: CERTIFICATE_IDENTITY and CERTIFICATE_OIDC_ISSUER name the signer.
# Needs docker with contractlens/{server,web,mcp,ai-worker}:release loaded, cosign v3 and helm.
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
[ $# -ge 4 ] || { sed -n '2,16p' "$0" >&2; exit 2; }
DIST="$1" REGISTRY="$2" VERSION="$3" SBOM_DIR="$4"; shift 4
sign=(--yes) trust=()
if [ "${1:-}" = "--key" ]; then
  [ "${3:-}" = "--signing-config" ] || { echo "assemble: --key needs --signing-config" >&2; exit 2; }
  sign+=(--key "$2.key" --signing-config "$4")
  trust=(--key "$2.pub")
else
  trust=(--certificate-identity "${CERTIFICATE_IDENTITY:?}" --certificate-oidc-issuer "${CERTIFICATE_OIDC_ISSUER:?}")
fi
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

# 1. Images: push, record the registry digest, sign and attach the SBOM to exactly that digest.
: > "$DIST/images.txt"
for img in server web mcp ai-worker; do
  repo="$REGISTRY/$img"
  docker tag "contractlens/$img:release" "$repo:$VERSION"
  docker push --quiet "$repo:$VERSION" >/dev/null
  digest="$(docker image inspect --format '{{range .RepoDigests}}{{println .}}{{end}}' "$repo:$VERSION" | grep -F "$repo@sha256:" | head -1)"
  [ -n "$digest" ] || { echo "assemble: no registry digest for $repo:$VERSION" >&2; exit 1; }
  cosign sign "${sign[@]}" "$digest"
  cosign attest "${sign[@]}" --type cyclonedx --predicate "$SBOM_DIR/image-$img.cdx.json" "$digest"
  echo "$digest" >> "$DIST/images.txt"
done

# 2. Chart: the packaged defaults and values-images.yaml name the images by digest.
python3 - "$ROOT/deploy/helm/contractlens" "$work/contractlens" "$DIST" <<'PY'
import re, shutil, sys
from pathlib import Path

src, out, dist = map(Path, sys.argv[1:])
shutil.copytree(src, out)
values = (out / "values.yaml").read_text(encoding="utf-8")
lines = []
for ref in (dist / "images.txt").read_text(encoding="utf-8").split():
    key = {"ai-worker": "aiWorker"}.get(name := ref.split("@")[0].rsplit("/", 1)[1], name)
    values, n = re.subn(rf"^  {key}: contractlens/\S+$", f"  {key}: {ref}", values, flags=re.M)
    if n != 1:
        sys.exit(f"values.yaml has no single image.{key}")
    lines.append(f"  {key}: {ref}\n")
(out / "values.yaml").write_text(values, encoding="utf-8")
(dist / "values-images.yaml").write_text("image:\n" + "".join(lines), encoding="utf-8")
PY
helm lint "$work/contractlens"
helm package "$work/contractlens" --version "${VERSION#v}" --app-version "${VERSION#v}" --destination "$DIST"

# 3. Checksums over every file, then the signature.
(cd "$DIST" && rm -f SHA256SUMS SHA256SUMS.sigstore.json && sha256sum -- * > "$work/SHA256SUMS" && mv "$work/SHA256SUMS" . \
  && cosign sign-blob "${sign[@]}" --bundle SHA256SUMS.sigstore.json SHA256SUMS >/dev/null && cat SHA256SUMS)

# 4. What a user runs.
bash "$HERE/verify.sh" "$DIST" "${trust[@]}" --images
