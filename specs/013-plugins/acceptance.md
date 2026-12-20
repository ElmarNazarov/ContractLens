# Acceptance: Plugins

Build the reference plugins, then run the tests (a missing module fails with
`CONTRACTLENS_REQUIRE_PLUGIN=1` and is skipped without it):

```
cargo build -p contractlens-plugin-avro -p contractlens-plugin-gtin --profile wasm --target wasm32-unknown-unknown
cargo test -p contractlens-verify --test plugin_ops
cargo test -p contractlens-compile --test plugin_adapter --test plugin_avro
cargo test -p contractlens-cli --test plugin --test plugin_adapter
cargo test -p contractlens-server --test plugins
```

Contract suite of any plugin: `contractlens plugin test <dir>`.

Evidence per requirement is listed in `docs/specifications/traceability.yaml`. Acceptance is recorded by the maintainer, not by CI or agents.
