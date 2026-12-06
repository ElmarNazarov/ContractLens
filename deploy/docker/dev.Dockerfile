# Reference Linux x86_64 toolchain image: Rust + pinned Debian Z3 + Python (venv) + Node.
FROM rust:1.100-trixie
RUN apt-get update \
 && apt-get install -y --no-install-recommends z3=4.13.3-1 python3 python3-venv python3-pip nodejs npm \
 && rm -rf /var/lib/apt/lists/* \
 && rustup target add wasm32-unknown-unknown \
 && rustup component add clippy rustfmt
RUN python3 -m venv /opt/venv \
 && /opt/venv/bin/pip install --no-cache-dir wasmtime==51.0.0 z3-solver==4.13.3.0
ENV PATH=/opt/venv/bin:$PATH \
    CONTRACTLENS_SOLVER=z3
