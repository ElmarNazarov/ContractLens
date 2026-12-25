# Install ContractLens

ContractLens is pre-release. Release candidates are for evaluation and appear on the
[releases page](https://github.com/ElmarNazarov/ContractLens/releases); [verify](#verify-a-release) one before
you use it. This guide installs from source. Check which platforms have been tested in
[`docs/compatibility.md`](../compatibility.md). The full flag reference is
[`docs/reference/cli.md`](../reference/cli.md).

## 1. Local CLI from source (reference: Linux x86_64)

Requirements: Docker. Rust, Z3, Python and Node run inside the pinned toolchain image, so the host
needs nothing else.

```sh
git clone <repository> contractlens && cd contractlens
docker build -t contractlens-dev:local -f deploy/docker/dev.Dockerfile deploy/docker
docker run --rm -v "$PWD:/src" -v cl-target:/target -e CARGO_TARGET_DIR=/target -w /src contractlens-dev:local \
  sh -c 'cargo build --locked --release -p contractlens-cli && \
         cargo build --locked -p contractlens-wasm-runtime --profile wasm --target wasm32-unknown-unknown'
```

With [`just`](https://github.com/casey/just) installed, `just image && just build` does the same.

The CLI needs:

- a solver: Z3 4.13.3. Use `CONTRACTLENS_SOLVER=z3` for the `z3` binary on `PATH`, or
  `CONTRACTLENS_SOLVER=python:verifier/solver-supervisor/z3_runner.py` with
  `pip install z3-solver==4.13.3.0` where only the wheel exists (macOS, Windows);
- the WASM runtime for `compile` and adapters. Use `CONTRACTLENS_RUNTIME_WASM=<path to contractlens_wasm_runtime.wasm>`,
  or keep `contractlens_runtime.wasm` next to the binary. Set `CONTRACTLENS_RUNTIME_SHA256` to the
  audited digest to enforce it. Release builds bake that digest in.

Check the installation from an example directory:

<!-- smoke -->
```sh
cd examples/status-collision
contractlens doctor
contractlens check mappings/order-to-invoice.yaml
```

`doctor` exits 5 when no solver answers; verification is not possible then.

Next: [Your first mapping](first-mapping.md).

## 2. macOS and Windows (smoke level)

Install Rust with rustup. `rust-toolchain.toml` selects 1.100.1 automatically. Then:

```sh
pip install z3-solver==4.13.3.0
cargo build --locked --release -p contractlens-cli
CONTRACTLENS_SOLVER="python:$PWD/verifier/solver-supervisor/z3_runner.py" bash scripts/smoke-portable.sh target/release/contractlens
```

On Windows, run `pwsh scripts/smoke-portable.ps1 -Cli target\release\contractlens.exe` after setting
`$env:CONTRACTLENS_SOLVER = "python:" + (Resolve-Path verifier/solver-supervisor/z3_runner.py)`.
These platforms are smoke-tested only (see the compatibility matrix).

## 3. Team stack with Docker Compose

```sh
sh deploy/compose/init.sh       # writes deploy/compose/.env and .pg_password, prints the API token once
docker compose -f deploy/compose/docker-compose.yml up -d --build
curl -fsS http://127.0.0.1:8080/health
```

The API and web UI listen on 127.0.0.1 only. Put a TLS-terminating proxy in front of them before
exposing them. `scripts/docs-smoke.sh --compose` runs this sequence plus one verification job, then
removes the stack.

Optional profiles: `--profile ai` (suggestion worker, provider off unless configured) and
`--profile mcp` (HTTP MCP bridge).

## 4. Kubernetes with Helm

```sh
kubectl create secret generic contractlens \
  --from-literal=database-url='postgres://...' \
  --from-literal=tokens='admin:<sha256 of the token>:operator'
helm install contractlens deploy/helm/contractlens
```

Pin images by digest in production: pass a values file whose `image.*` entries use
`registry/contractlens/server@sha256:...`. A published release ships that file. Workers run without
ingress, under a NetworkPolicy.

## 5. Monitoring

Point Prometheus at the metrics listener with `deploy/observability/prometheus.yml`, load
`deploy/observability/alerts.yml`, and import `deploy/observability/dashboards/contractlens-overview.json`.
See [`deploy/observability/README.md`](../../deploy/observability/README.md).

## Verify a release

Download all files of a release into one directory and verify them before installing:

```sh
scripts/release/verify.sh <download-dir> \
  --certificate-identity "https://github.com/<owner>/<repo>/.github/workflows/release.yml@refs/tags/<tag>" \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com \
  --repo <owner>/<repo>
```

The script checks the Sigstore signature on `SHA256SUMS`, every archive checksum, the WASM runtime
digest shipped with the binaries and, with `--repo`, the GitHub build-provenance attestation. It needs
`cosign` v3 and, for `--repo`, the GitHub CLI. Use exactly the identity published in the release
notes. Do not install an archive that fails any check.

A release candidate has a tag such as `v0.1.0-rc.1`. Its known limits are in `docs/releases/`.
