# Acceptance: AI mapping suggestions and repair candidates

Run:

```
cd services/ai-worker && pytest
cargo test -p contractlens-server --test ai
cargo test -p contractlens-server --lib ai::
cargo test -p contractlens-cli --lib suggest
cargo test -p contractlens-verify --test repairs
```

Evidence per requirement is listed in `docs/specifications/traceability.yaml`. Acceptance is recorded by the maintainer, not by CI or agents.
