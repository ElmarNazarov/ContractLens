# Test plan: Python and TypeScript SDKs

> Written after the implementation, to close the SD-03 artifact gap. It is not backdated and does not claim the feature was planned this way before coding.
> Master spec revision: sha256 65e3b1f30f2f. Current status and evidence live in
> `docs/specifications/traceability.yaml` (`python scripts/spec/check.py --rtm md`).

## Strategy

- `sdk/python/tests/test_sdk.py` and `sdk/typescript/test/sdk.test.mjs` run against a real server binary; CI fails if any test is skipped.
- Negative cases: typed errors per problem code, idempotency replays.
- `sdk/python/tests/test_client.py` covers, without a server, typed errors for every code and for answers that are not
  problem documents, retries with the caller's idempotency key, paging, and polling with backoff and timeout.

This folder owns no requirement ID; its behaviour is verified through the IDs listed in its spec.md scope.

## Contracts

- REST API v1 consumer (`schemas/openapi.json`)
- Python package `contractlens` (`sdk/python`), npm package (`sdk/typescript`)
