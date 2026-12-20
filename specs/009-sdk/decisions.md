# Decisions: Python and TypeScript SDKs

Reversible defaults chosen during implementation (D0). Architecture decisions live in `docs/adr/`.

- **Hand-written, contract-tested.** Both SDKs stay small hand-written clients; `sdk/python/tests/test_openapi_conformance.py`
  and `sdk/typescript/test/openapi.test.mjs` fail when a request path is not a documented operation, when the error
  classes differ from `Problem.code`, or when the status, verdict, job state or job kind enums differ from the document.
- **Stale is never proved.** `JobResult.proved` (Python) and `isVerified` (TypeScript) require a succeeded, verified and
  non-stale job. Staleness comes from the server's computed `stale` field; with older servers `staleAt` counts.
- **Unknown problem codes** raise the base error class rather than failing to parse.
