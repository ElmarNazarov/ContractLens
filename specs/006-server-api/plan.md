# Plan: REST API v1, jobs and governance

- `crates/server`: `api.rs` (router and core handlers), `api_policy.rs` (policy, settings, approval requests), `api_annotations.rs` (annotation sets, approved references), `api_artifacts.rs` (staleness of artifacts and bundles), `api_lists.rs` (console lists), `auth.rs` (tokens, OIDC via pinned JWKS), `db.rs` (file store or PostgreSQL), `worker.rs`
- `schemas/openapi.json` generated from the router
- `crates/core/src/weakening.rs`: contract-weakening diff between mapping revisions
