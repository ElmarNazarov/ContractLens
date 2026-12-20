# ContractLens API/worker image: server + CLI + pinned WASM runtime + pinned Z3 (Debian trixie 4.13.3).
FROM rust:1.100-trixie@sha256:d8efef4176c256ac3b3a94cb964ce570e37906df5a818b4e8a0993a886b5932f AS build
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

FROM debian:trixie-slim@sha256:353279db7fe205451ab3aaf24621c31ce51c344b72fc8a1e9e8003dc03833747
RUN apt-get update && apt-get install -y --no-install-recommends z3=4.13.3-1 ca-certificates && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 --home /var/lib/contractlens contractlens \
 && mkdir -p /var/lib/contractlens && chown contractlens /var/lib/contractlens
COPY --from=build /src/target/release/contractlens-server /src/target/release/contractlens /usr/local/bin/
COPY --from=build /src/target/wasm32-unknown-unknown/wasm/contractlens_wasm_runtime.wasm /usr/local/bin/contractlens_runtime.wasm
ENV CONTRACTLENS_SOLVER=z3 CONTRACTLENS_DATA_DIR=/var/lib/contractlens CONTRACTLENS_BIND=0.0.0.0:8080 \
    CONTRACTLENS_HEARTBEAT_FILE=/tmp/contractlens-heartbeat
USER 10001
EXPOSE 8080
# Both roles write a heartbeat file every 5 s (the worker has no listener); `probe` fails when it
# is older than 30 s. The API is also checked over HTTP by Compose and Kubernetes.
HEALTHCHECK --interval=15s --timeout=5s --start-period=20s CMD ["contractlens-server", "probe", "--max-age", "30"]
ENTRYPOINT ["contractlens-server"]
