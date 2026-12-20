#!/usr/bin/env sh
# Generates the local secret files of the Compose profile. Prints the API token once.
#   .pg_password  database password        (secret pg_password)
#   .api_tokens   hashed API tokens        (secret api_tokens; re-read by the server on change)
#   .signing_key  32-byte bundle signing seed, hex (secret signing_key)
#   .ai_token     bearer token the API presents to the optional AI worker (secret ai_token)
#   .env          non-secret settings for docker compose
# The files are bind-mounted into the containers, which run as uid 10001: keep them readable
# for that user and keep the directory private (see docs/operations/runbook.md, "Secrets").
set -eu
cd "$(dirname "$0")"
for f in .env .pg_password .api_tokens .signing_key .ai_token; do
  [ -e "$f" ] && { echo "$f exists; delete the secret files to regenerate (see the runbook for rotation)"; exit 1; }
done
hex() { head -c "$1" /dev/urandom | od -An -tx1 | tr -d ' \n'; }
PG=$(hex 24)
TOKEN=$(hex 32)
HASH=$(printf %s "$TOKEN" | sha256sum | cut -d' ' -f1)
printf %s "$PG" > .pg_password
# Provider API key for the optional `ai` profile (openai-compatible); empty until you fill it.
[ -f .ai_key ] || { : > .ai_key; chmod 600 .ai_key; }
printf 'admin:%s:operator\n' "$HASH" > .api_tokens
hex 32 > .signing_key
hex 32 > .ai_token
printf '# Non-secret Compose settings; secrets live in .pg_password, .api_tokens, .signing_key, .ai_token.\n' > .env
echo "API token (store it now, it is not saved): $TOKEN"
