#!/usr/bin/env bash
# Contract test of the S3 content-addressed store (CL-FR-38) against a pinned SeaweedFS
# (Apache-2.0) on a private Docker network. Nothing is published on the host and the
# credentials are random and local to this run.
#
# The image is pinned here; replace the tag by a digest (image@sha256:...) once the owner
# has approved the image and its license (see docs/operations/backup.md, "S3 store").
# Usage: scripts/test-s3.sh            (from the repository root; needs contractlens-dev:local)
# CL_S3_TEST_COMMAND runs an already built test binary instead of compiling one.
set -euo pipefail
IMAGE=${CONTRACTLENS_S3_TEST_IMAGE:-chrislusf/seaweedfs:3.80}
NET=cl-s3-test-$$
NAME=cl-s3-$$
work=$(mktemp -d)
# Docker Desktop needs a Windows path for files that Git Bash keeps under /tmp.
host_work=$work
if command -v cygpath >/dev/null 2>&1; then host_work=$(cygpath -m "$work"); fi
cleanup() { docker rm -f "$NAME" >/dev/null 2>&1 || true; docker network rm "$NET" >/dev/null 2>&1 || true; rm -rf "$work"; }
trap cleanup EXIT

key=$(head -c 12 /dev/urandom | od -An -tx1 | tr -d ' \n')
secret=$(head -c 24 /dev/urandom | od -An -tx1 | tr -d ' \n')
printf '{"identities":[{"name":"contractlens","credentials":[{"accessKey":"%s","secretKey":"%s"}],"actions":["Admin","Read","Write","List","Tagging"]}]}\n' "$key" "$secret" > "$work/s3.json"
printf '{"accessKeyId":"%s","secretAccessKey":"%s"}\n' "$key" "$secret" > "$work/credentials.json"
chmod 0644 "$work/s3.json" "$work/credentials.json"

root=$(pwd)
# The test network has no way out, so dependencies are fetched and the test is compiled before it.
if [ -z "${CL_S3_TEST_COMMAND:-}" ]; then
  MSYS_NO_PATHCONV=1 docker run --rm \
    -v "$root:/src" -v cl-cargo:/usr/local/cargo/registry -v "${CL_TARGET_VOLUME:-cl-target}:/target" \
    -e CARGO_TARGET_DIR=/target -e CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}" \
    -w /src contractlens-dev:local cargo test --locked -p contractlens-server --test s3 --no-run
fi

docker network create --internal "$NET" >/dev/null
MSYS_NO_PATHCONV=1 docker run -d --name "$NAME" --network "$NET" -v "$host_work/s3.json:/etc/seaweedfs/s3.json:ro" \
  "$IMAGE" server -dir=/data -s3 -s3.port=8333 -s3.config=/etc/seaweedfs/s3.json >/dev/null
ready=0
for _ in $(seq 1 60); do
  if docker exec "$NAME" sh -c 'echo "s3.bucket.create -name contractlens-test" | weed shell' >/dev/null 2>&1 \
    && docker exec "$NAME" sh -c 'echo "s3.bucket.list" | weed shell' 2>/dev/null | grep -q contractlens-test; then
    ready=1
    break
  fi
  sleep 1
done

[ "$ready" = 1 ] || { echo "the S3 test server did not become ready" >&2; docker logs --tail 20 "$NAME" >&2; exit 1; }

MSYS_NO_PATHCONV=1 docker run --rm --network "$NET" \
  -v "$root:/src" -v cl-cargo:/usr/local/cargo/registry -v "${CL_TARGET_VOLUME:-cl-target}:/target" \
  -v "$host_work/credentials.json:/run/secrets/s3.json:ro" \
  -e CARGO_TARGET_DIR=/target -e CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}" \
  -e CONTRACTLENS_TEST_S3_ENDPOINT="http://$NAME:8333" \
  -e CONTRACTLENS_TEST_S3_BUCKET=contractlens-test \
  -e CONTRACTLENS_TEST_S3_CREDENTIALS_FILE=/run/secrets/s3.json \
  -w /src contractlens-dev:local bash -c "${CL_S3_TEST_COMMAND:-cargo test --locked --offline -p contractlens-server --test s3 -- --nocapture}"
