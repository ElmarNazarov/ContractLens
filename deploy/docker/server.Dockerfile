# ContractLens API/worker image: server + CLI + pinned WASM runtime + pinned Z3 (Debian trixie 4.13.3).
FROM rust:1.100-trixie AS build
RUN rustup target add wasm32-unknown-unknown
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates crates
COPY plugins plugins
COPY schemas schemas
# The runtime is built first; its SHA-256 is baked into the release binaries, which are built with
# require-runtime-pin so that they refuse any other (or an unpinned) runtime module (fail closed).
RUN cargo build --locked -p contractlens-wasm-runtime --profile wasm --target wasm32-unknown-unknown \
 && CONTRACTLENS_RUNTIME_SHA256="sha256:$(sha256sum target/wasm32-unknown-unknown/wasm/contractlens_wasm_runtime.wasm | cut -d' ' -f1)" \
 && export CONTRACTLENS_RUNTIME_SHA256 && echo "runtime pin: $CONTRACTLENS_RUNTIME_SHA256" \
 && cargo build --locked --release -p contractlens-server -p contractlens-cli --features contractlens-compile/require-runtime-pin

FROM debian:trixie-slim
RUN apt-get update && apt-get install -y --no-install-recommends z3=4.13.3-1 ca-certificates && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 --home /var/lib/contractlens contractlens \
 && mkdir -p /var/lib/contractlens && chown contractlens /var/lib/contractlens
COPY --from=build /src/target/release/contractlens-server /src/target/release/contractlens /usr/local/bin/
COPY --from=build /src/target/wasm32-unknown-unknown/wasm/contractlens_wasm_runtime.wasm /usr/local/bin/contractlens_runtime.wasm
ENV CONTRACTLENS_SOLVER=z3 CONTRACTLENS_DATA_DIR=/var/lib/contractlens CONTRACTLENS_BIND=0.0.0.0:8080
USER 10001
EXPOSE 8080
HEALTHCHECK --interval=15s --timeout=3s CMD ["contractlens", "--version"]
ENTRYPOINT ["contractlens-server"]
