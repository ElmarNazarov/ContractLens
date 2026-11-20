# Reference Linux x86_64 toolchain image: Rust + pinned Debian Z3 + Python + Node.
FROM rust:1.100-trixie
RUN apt-get update \
 && apt-get install -y --no-install-recommends z3 python3 python3-venv python3-pip nodejs npm \
 && rm -rf /var/lib/apt/lists/* \
 && rustup target add wasm32-unknown-unknown \
 && rustup component add clippy rustfmt
ENV CONTRACTLENS_SOLVER=z3
