# Run the server API tests against a throwaway PostgreSQL container.
$root = Split-Path -Parent $PSScriptRoot
docker network create cl-test 2>$null | Out-Null
docker rm -f cl-pg 2>$null | Out-Null
docker run -d --name cl-pg --network cl-test -e POSTGRES_PASSWORD=pg-test-canary-71c4 -e POSTGRES_DB=contractlens postgres:17-alpine | Out-Null
Start-Sleep -Seconds 6
docker run --rm --network cl-test -v "${root}:/src" -v cl-cargo:/usr/local/cargo/registry -v cl-target:/target -e CARGO_TARGET_DIR=/target `
  -e CONTRACTLENS_TEST_DATABASE_URL=postgres://postgres:pg-test-canary-71c4@cl-pg/contractlens -w /src contractlens-dev:local `
  cargo test -p contractlens-server --release --test api postgres_backend_lifecycle -- --nocapture
$code = $LASTEXITCODE
docker rm -f cl-pg | Out-Null
exit $code
