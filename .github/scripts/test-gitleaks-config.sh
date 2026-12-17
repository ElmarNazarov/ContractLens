#!/usr/bin/env bash
# Negative control for .gitleaks.toml: in a throwaway repository, the allowlisted sample GUID passes and a
# generated GitHub-token-shaped string is still reported. Needs gitleaks 8.30.1 and git.
set -euo pipefail
CONFIG="$(cd "$(dirname "$0")/../.." && pwd)/.gitleaks.toml"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
cd "$work"
git init -q . && git config user.email ci@example.invalid && git config user.name ci
scan() { gitleaks git --no-banner --redact --exit-code 1 --config "$CONFIG" . >/dev/null 2>&1; }

printf 'Ref_Key = "3f2504e0-4f89-11d3-9a0c-0305e82c3301"\n' > fixture.txt
git add fixture.txt && git commit -qm fixture
scan || { echo "FAIL the allowlisted sample GUID is reported"; exit 1; }
echo "ok   allowlisted sample GUID passes"

token="ghp_$(head -c 512 /dev/urandom | tr -dc 'A-Za-z0-9' | head -c 36)"
printf 'github_token = "%s"\n' "$token" > leak.txt
git add leak.txt && git commit -qm leak
if scan; then echo "FAIL a GitHub token is not reported"; exit 1; fi
echo "ok   a GitHub token is still reported"
