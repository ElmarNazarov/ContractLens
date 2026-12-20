# Run the server test suite against a throwaway PostgreSQL container (CL-T-32).
# Every test app gets a fresh schema of the test database (CONTRACTLENS_TEST_BACKEND=postgres),
# and the PostgreSQL-only tests (migrations, outbox rollback) run as well.
# Usage: ./scripts/test-postgres.ps1 [extra cargo test args, e.g. --test api]
$root = Split-Path -Parent $PSScriptRoot
docker network create cl-test 2>$null | Out-Null
docker rm -f cl-pg 2>$null | Out-Null
docker run -d --name cl-pg --network cl-test -e POSTGRES_PASSWORD=pg-test-canary-71c4 -e POSTGRES_DB=contractlens postgres:17-alpine | Out-Null
for ($i = 0; $i -lt 30; $i++) {
  docker exec cl-pg pg_isready -h 127.0.0.1 -U postgres *> $null
  if ($LASTEXITCODE -eq 0) { break }
  Start-Sleep -Seconds 1
}
docker run --rm --network cl-test -v "${root}:/src" -v cl-cargo:/usr/local/cargo/registry -v cl-target:/target -e CARGO_TARGET_DIR=/target `
  -e CONTRACTLENS_TEST_DATABASE_URL=postgres://postgres:pg-test-canary-71c4@cl-pg/contractlens -e CONTRACTLENS_TEST_BACKEND=postgres -w /src contractlens-dev:local `
  cargo test -p contractlens-server @args
$code = $LASTEXITCODE
docker rm -f cl-pg | Out-Null
exit $code
