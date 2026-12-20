#!/usr/bin/env bash
# Live OIDC check against a local, self-hosted Keycloak (Apache-2.0) container.
#
#   scripts/oidc-keycloak-test.sh [path/to/contractlens-server]
#
# Starts a pinned Keycloak in dev mode on 127.0.0.1, creates a throwaway realm, client and user,
# pins the realm's signing keys in a JWKS file, starts contractlens-server in team mode against
# it and checks: a real access token authenticates as oidc:<sub>; a non-member gets 404; a token
# for another audience, a tampered token and a token signed by a key that is not pinned get 401.
#
# This is a local run against one self-hosted identity provider, not a certification of any
# identity-provider product or vendor. It is not part of `cargo test`. Nothing is sent anywhere
# except the image pull; every credential is random and lives in a temporary directory that is
# removed on exit. Needs docker, curl and python3.
set -euo pipefail

KEYCLOAK_IMAGE=${KEYCLOAK_IMAGE:-quay.io/keycloak/keycloak:26.0.7}
SERVER_BIN=${1:-${CONTRACTLENS_SERVER_BIN:-target/release/contractlens-server}}
[ -x "$SERVER_BIN" ] || { echo "contractlens-server not found at $SERVER_BIN (argument or CONTRACTLENS_SERVER_BIN)"; exit 2; }
for tool in docker curl python3; do
  command -v "$tool" >/dev/null || { echo "$tool is required"; exit 2; }
done

work=$(mktemp -d)
name="cl-oidc-keycloak-$$"
server_pid=""
cleanup() {
  [ -n "$server_pid" ] && kill "$server_pid" 2>/dev/null || true
  docker rm -f "$name" >/dev/null 2>&1 || true
  rm -rf "$work"
}
trap cleanup EXIT

rand() { head -c 24 /dev/urandom | od -An -tx1 | tr -d ' \n'; }
free_port() { python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])'; }
json() { python3 -c "import json,sys; print(json.load(sys.stdin)$1)"; }

kc_port=$(free_port)
api_port=$(free_port)
admin_pw=$(rand)
user_pw=$(rand)
api_token=$(rand)

echo "== starting $KEYCLOAK_IMAGE on 127.0.0.1:$kc_port"
docker run -d --name "$name" -p "127.0.0.1:$kc_port:8080" \
  -e KC_BOOTSTRAP_ADMIN_USERNAME=admin -e KC_BOOTSTRAP_ADMIN_PASSWORD="$admin_pw" \
  "$KEYCLOAK_IMAGE" start-dev >/dev/null
for _ in $(seq 1 120); do
  curl -sf "http://127.0.0.1:$kc_port/realms/master" >/dev/null && break
  sleep 2
done
curl -sf "http://127.0.0.1:$kc_port/realms/master" >/dev/null || { docker logs "$name" | tail -40; echo "Keycloak did not start"; exit 1; }

kcadm() { docker exec "$name" /opt/keycloak/bin/kcadm.sh "$@"; }
kcadm config credentials --server http://localhost:8080 --realm master --user admin --password "$admin_pw" >/dev/null
kcadm create realms -s realm=contractlens -s enabled=true >/dev/null
make_client() { # client id, audience (empty: none)
  local id
  id=$(kcadm create clients -r contractlens -s clientId="$1" -s publicClient=true \
        -s directAccessGrantsEnabled=true -s standardFlowEnabled=false -i)
  if [ -n "$2" ]; then
    kcadm create "clients/$id/protocol-mappers/models" -r contractlens \
      -s name=audience -s protocol=openid-connect -s protocolMapper=oidc-audience-mapper \
      -s 'config."included.custom.audience"'="$2" -s 'config."access.token.claim"=true' >/dev/null
  fi
}
make_client contractlens-cli contractlens-api
make_client other-app ""
for u in alice mallory; do
  kcadm create users -r contractlens -s username="$u" -s enabled=true -s email="$u@example.test" \
    -s emailVerified=true -s firstName="$u" -s lastName=test >/dev/null
  kcadm set-password -r contractlens --username "$u" --new-password "$user_pw" >/dev/null
done

issuer="http://127.0.0.1:$kc_port/realms/contractlens"
token_for() { # user, client
  curl -sf -d grant_type=password -d client_id="$2" -d username="$1" -d password="$user_pw" -d scope=openid \
    "$issuer/protocol/openid-connect/token" | json '["access_token"]'
}

echo "== pinning the realm signing keys"
curl -sf "$issuer/protocol/openid-connect/certs" | python3 -c '
import json, sys
keys = [k for k in json.load(sys.stdin)["keys"] if k.get("use") == "sig"]
assert keys, "no signing keys"
json.dump({"keys": keys}, sys.stdout)' > "$work/jwks.json"

hash=$("$SERVER_BIN" hash-token "$api_token")
cat > "$work/server.json" <<EOF
{"mode": "team", "bind": "127.0.0.1:$api_port", "dataDir": "$work/data",
 "auth": {"tokens": [{"principal": "admin", "sha256": "$hash"}],
          "oidc": {"issuer": "$issuer", "audience": "contractlens-api", "jwksFile": "$work/jwks.json"}}}
EOF
CONTRACTLENS_LOG_FORMAT=json "$SERVER_BIN" --config "$work/server.json" 2> "$work/server.log" &
server_pid=$!
for _ in $(seq 1 100); do curl -sf "http://127.0.0.1:$api_port/health" >/dev/null && break; sleep 0.2; done

api() { # token method path [body] -> prints status
  curl -s -o "$work/body" -w '%{http_code}' -X "$2" -H "authorization: Bearer $1" \
    -H 'content-type: application/json' ${4:+-d "$4"} "http://127.0.0.1:$api_port$3"
}
fail=0
expect() { # want got label
  if [ "$1" = "$2" ]; then echo "ok   $3 ($2)"; else echo "FAIL $3: want $1, got $2: $(cat "$work/body")"; fail=1; fi
}

alice=$(token_for alice contractlens-cli)
mallory=$(token_for mallory contractlens-cli)
other_aud=$(token_for alice other-app)
alice_sub=$(python3 - "$alice" <<'EOF'
import base64, json, sys
p = sys.argv[1].split(".")[1]
print(json.loads(base64.urlsafe_b64decode(p + "=" * (-len(p) % 4)))["sub"])
EOF
)

expect 201 "$(api "$api_token" POST /v1/projects '{"name":"oidc-live"}')" "admin creates a project"
pid=$(json '["id"]' < "$work/body")
expect 200 "$(api "$api_token" POST "/v1/projects/$pid/members" "{\"principal\":\"oidc:$alice_sub\",\"role\":\"Developer\"}")" "admin adds oidc:<sub of alice>"
expect 200 "$(api "$alice" GET "/v1/projects/$pid")" "alice (member) reads the project"
expect 404 "$(api "$mallory" GET "/v1/projects/$pid")" "mallory (authenticated, not a member)"
expect 401 "$(api "$other_aud" GET /v1/projects)" "token issued for another audience"
tampered="${alice%?}$( [ "${alice: -1}" = A ] && echo B || echo A )"
expect 401 "$(api "$tampered" GET /v1/projects)" "token with a modified signature"
# Rotate the realm keys: tokens signed by the new key are refused until the JWKS is re-pinned.
kcadm create components -r contractlens -s name=rotated -s providerId=rsa-generated \
  -s providerType=org.keycloak.keys.KeyProvider -s 'config.priority=["500"]' >/dev/null
rotated=$(token_for alice contractlens-cli)
expect 401 "$(api "$rotated" GET /v1/projects)" "token signed by a key that is not pinned"
curl -sf "$issuer/protocol/openid-connect/certs" | python3 -c '
import json, sys
json.dump({"keys": [k for k in json.load(sys.stdin)["keys"] if k.get("use") == "sig"]}, sys.stdout)' > "$work/jwks.json.new"
mv "$work/jwks.json.new" "$work/jwks.json"
kill -HUP "$server_pid"
sleep 1
expect 200 "$(api "$rotated" GET "/v1/projects/$pid")" "same token after the JWKS is re-pinned (SIGHUP)"

if grep -q -e "$user_pw" -e "$api_token" -e "$alice" "$work/server.log"; then
  echo "FAIL credentials appear in the server log"; fail=1
fi
version=$(docker exec "$name" /opt/keycloak/bin/kc.sh --version 2>/dev/null | head -1 || true)
if [ "$fail" = 0 ]; then
  echo "PASS: local self-hosted Keycloak run ($KEYCLOAK_IMAGE${version:+, $version}); not a certification of any vendor"
else
  echo "FAILED (server log: kept below)"; tail -20 "$work/server.log"; exit 1
fi
