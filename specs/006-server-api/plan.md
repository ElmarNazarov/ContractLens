# Plan: REST API v1, jobs and governance

- `crates/server`: `api.rs`, `auth.rs` (tokens, OIDC via pinned JWKS), `db.rs` (file store or PostgreSQL), `worker.rs`
- `schemas/openapi.json` generated from the router
