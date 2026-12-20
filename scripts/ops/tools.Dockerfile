# Ops tools image (coverage, supply chain, Python type checks) on top of the reference toolchain
# image. Every tool is pinned to an exact version; bump them in one reviewed change.
#   docker build -t contractlens-ops:local -f scripts/ops/tools.Dockerfile scripts/ops
# `just coverage` and `just supply-chain` use it; CI installs the same versions directly.
ARG BASE=contractlens-dev:local
FROM ${BASE}
# Branch coverage (`cargo llvm-cov --branch`) needs a nightly compiler: pin one next to the stable
# toolchain from rust-toolchain.toml. The stable toolchain stays the default.
ARG NIGHTLY=nightly-2026-12-01
RUN rustup toolchain install ${NIGHTLY} --profile minimal --component llvm-tools-preview \
 && CARGO_BUILD_JOBS=2 cargo install --locked cargo-llvm-cov@0.9.4 cargo-deny@0.22.3 cargo-audit@0.23.0 cargo-cyclonedx@0.5.10 \
 && rm -rf /usr/local/cargo/registry/cache /usr/local/cargo/registry/src
RUN /opt/venv/bin/pip install --no-cache-dir uv==0.14.0 pip-audit==2.10.1 mypy==2.5.0 ruff==0.17.8 \
    pytest==9.2.0 pytest-cov==7.1.0 coverage==7.18.0
ENV CONTRACTLENS_COVERAGE_TOOLCHAIN=${NIGHTLY}
# scripts/ops/sbom.sh uses `npm sbom` (npm >= 10); the base image has Debian's npm 9.2.
# pnpm audits the web lockfile.
RUN npm install -g --no-audit --no-fund npm@10.9.11 pnpm@10.34.10
# Release verification (scripts/release/test-verify.sh) and the secret scan, checksum-verified; the same
# versions as the CI supply-chain job.
ARG COSIGN_VERSION=v3.1.7
ARG COSIGN_SHA256=51c91de4d1a42872db0067b48518175e8cb08f6c1d53c21bdc8cb1c552f53afe
ARG SYFT_VERSION=1.58.0
ARG SYFT_SHA256=8bf6b1b9f1cd0b9eaca595f8f4b45f5d2815850a5b0f78d31fac0023772d24e8
ARG GITLEAKS_VERSION=8.30.1
ARG GITLEAKS_SHA256=551f6fc83ea457d62a0d98237cbad105af8d557003051f41f3e7ca7b3f2470eb
RUN curl -fsSL -o /usr/local/bin/cosign https://github.com/sigstore/cosign/releases/download/${COSIGN_VERSION}/cosign-linux-amd64 \
 && echo "${COSIGN_SHA256}  /usr/local/bin/cosign" | sha256sum -c - && chmod +x /usr/local/bin/cosign \
 && curl -fsSL -o /tmp/gitleaks.tgz https://github.com/gitleaks/gitleaks/releases/download/v${GITLEAKS_VERSION}/gitleaks_${GITLEAKS_VERSION}_linux_x64.tar.gz \
 && curl -fsSL -o /tmp/syft.tgz https://github.com/anchore/syft/releases/download/v${SYFT_VERSION}/syft_${SYFT_VERSION}_linux_amd64.tar.gz \
 && echo "${SYFT_SHA256}  /tmp/syft.tgz" | sha256sum -c - && tar -xzf /tmp/syft.tgz -C /usr/local/bin syft && rm /tmp/syft.tgz \
 && echo "${GITLEAKS_SHA256}  /tmp/gitleaks.tgz" | sha256sum -c - && tar -xzf /tmp/gitleaks.tgz -C /usr/local/bin gitleaks && rm /tmp/gitleaks.tgz
