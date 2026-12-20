#!/usr/bin/env sh
# Generates random S3 credentials for the SeaweedFS override (docker-compose.s3.yml):
# .s3_config (SeaweedFS identities) and .s3_credentials (read by API and workers).
set -eu
cd "$(dirname "$0")"
[ -f .s3_credentials ] && { echo ".s3_credentials exists; delete it (and .s3_config) to regenerate"; exit 1; }
umask 077
KEY=$(head -c 12 /dev/urandom | od -An -tx1 | tr -d ' \n')
SECRET=$(head -c 24 /dev/urandom | od -An -tx1 | tr -d ' \n')
printf '{"identities":[{"name":"contractlens","credentials":[{"accessKey":"%s","secretKey":"%s"}],"actions":["Read","Write","List","Tagging","Admin"]}]}\n' "$KEY" "$SECRET" > .s3_config
printf '{"accessKeyId":"%s","secretAccessKey":"%s"}\n' "$KEY" "$SECRET" > .s3_credentials
echo "wrote .s3_config and .s3_credentials"
