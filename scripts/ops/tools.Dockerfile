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
