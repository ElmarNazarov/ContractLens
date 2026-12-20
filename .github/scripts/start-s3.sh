#!/usr/bin/env bash
# Starts a pinned SeaweedFS S3 server in the background for the S3 store tests (CL-FR-38) inside a CI
# job container, where `docker run` is not available, and prints the CONTRACTLENS_TEST_S3_* settings
# for $GITHUB_ENV. scripts/test-s3.sh does the same with a container on a workstation.
#
#   bash .github/scripts/start-s3.sh >> "$GITHUB_ENV"
set -euo pipefail
VERSION=3.80
SHA256=b8eec95b1c022ce02e04b9b33172eada1d545b015cefd0279043a2ffde7ed76f
work=$(mktemp -d)
curl -fsSL -o "$work/weed.tgz" "https://github.com/seaweedfs/seaweedfs/releases/download/$VERSION/linux_amd64.tar.gz"
echo "$SHA256  $work/weed.tgz" | sha256sum -c - >&2
tar -xzf "$work/weed.tgz" -C "$work" weed

key=$(head -c 12 /dev/urandom | od -An -tx1 | tr -d ' \n')
secret=$(head -c 24 /dev/urandom | od -An -tx1 | tr -d ' \n')
printf '{"identities":[{"name":"contractlens","credentials":[{"accessKey":"%s","secretKey":"%s"}],"actions":["Admin","Read","Write","List","Tagging"]}]}\n' "$key" "$secret" > "$work/s3.json"
printf '{"accessKeyId":"%s","secretAccessKey":"%s"}\n' "$key" "$secret" > "$work/credentials.json"
mkdir -p "$work/data"
nohup "$work/weed" server -ip=127.0.0.1 -dir="$work/data" -s3 -s3.port=8333 -s3.config="$work/s3.json" > "$work/weed.log" 2>&1 &

for _ in $(seq 1 60); do
  if echo "s3.bucket.create -name contractlens-test" | "$work/weed" shell -master=127.0.0.1:9333 >/dev/null 2>&1 \
    && echo "s3.bucket.list" | "$work/weed" shell -master=127.0.0.1:9333 2>/dev/null | grep -q contractlens-test; then
    echo "CONTRACTLENS_TEST_S3_ENDPOINT=http://127.0.0.1:8333"
    echo "CONTRACTLENS_TEST_S3_BUCKET=contractlens-test"
    echo "CONTRACTLENS_TEST_S3_CREDENTIALS_FILE=$work/credentials.json"
    exit 0
  fi
  sleep 1
done
echo "the S3 test server did not become ready" >&2
tail -20 "$work/weed.log" >&2
exit 1
