#!/usr/bin/env sh
# Generates local secrets for the Compose profile. Prints the API token once.
set -eu
cd "$(dirname "$0")"
[ -f .env ] && { echo ".env exists; delete it to regenerate"; exit 1; }
PG=$(head -c 24 /dev/urandom | od -An -tx1 | tr -d ' \n')
TOKEN=$(head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \n')
HASH=$(printf %s "$TOKEN" | sha256sum | cut -d' ' -f1)
printf %s "$PG" > .pg_password
# Provider API key for the optional `ai` profile (openai-compatible); empty until you fill it.
[ -f .ai_key ] || { : > .ai_key; chmod 600 .ai_key; }
printf 'PG_PASSWORD=%s\nCONTRACTLENS_TOKENS=admin:%s:operator\n' "$PG" "$HASH" > .env
echo "API token (store it now, it is not saved): $TOKEN"
