# Plan: REST API v1, jobs and governance

- `crates/server`: `api.rs` (router and core handlers), `api_policy.rs` (policy, settings, approval requests), `api_annotations.rs` (annotation sets, approved references), `api_artifacts.rs` (staleness of artifacts and bundles), `api_lists.rs` (console lists), `auth.rs` (tokens, OIDC via pinned JWKS), `db.rs` (file store or PostgreSQL), `worker.rs`
- `schemas/openapi.json` generated from the router
- `crates/core/src/weakening.rs`: contract-weakening diff between mapping revisions

## State model

<!-- State and threat model added after the implementation (spec §16.3); it describes the current implementation. -->

Jobs (verification, compilation, drift, composition, bundle) move through
`queued -> running -> succeeded | failed | cancelled`.

- A worker claims a `queued` job, or a `running` job whose lease has expired, fairly across projects,
  and holds a lease (`leaseMs`, default 120 s). It renews the lease while it works. A worker that lost
  its lease cannot finish the job (`a_worker_that_lost_its_lease_cannot_finish_the_job`).
- A draining worker (SIGTERM) claims nothing more, lets running jobs finish within the drain timeout,
  then hands them back: `running -> queued`, lease cleared, a `released` event, the attempt not
  counted against the retry budget.
- Cancel moves a queued or running job to `cancelled`. Operators can cancel without reading payloads.
- Job events are appended with a per-job sequence number. SSE replays them in order.
- Idempotency keys reserve a scope while a request is in flight. A completed reservation returns the
  original object. A stale reservation is taken over, and a failed creation does not use up the key.
- Mapping lifecycle: a revision (immutable text) is approved into a version (immutable, records
  approver and time). A version can be revoked. A revoked version cannot be compiled, bundled or
  composed.
- Webhook deliveries are recorded by delivery id. A repeated id is rejected within the ±300 s window.

## Threat model

Rows that apply to this feature in [`docs/threat-model.md`](../../docs/threat-model.md): cross-project
artifact access, IDOR, cross-tenant access, credential leakage, replay/double side effect, confused
deputy, denial of service. The attacker is a remote caller or an authenticated member of another
project. Main controls: project scoping with 404 for non-members, roles with separation of duties,
hashed tokens, idempotency reservations, leases, and signed webhooks with dedup. Residual risk: OIDC
has not been tested against a live IdP, latency under load is unmeasured, and secret rotation is manual.
