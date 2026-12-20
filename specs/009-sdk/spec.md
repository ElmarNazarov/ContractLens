# 009-sdk: Python and TypeScript SDKs

## Scope

Thin typed clients over REST v1 with typed errors per problem code, automatic idempotency keys and job waiting.
They cover the CL-FR-31 operation set (inspect, plan, verify, test, compile, compose, drift, bundles, logical
versions), expose what a result is bound to (mapping versions, IR digests, semantics, compiler, solver, profile,
assumptions, per-obligation proof scope) and never report a stale result as proved. Requirements are tracked in the
features that own them; this folder records the SDK part.

## Requirements

| ID | Requirement | Status |
|---|---|---|

The SDK evidence for CL-FR-31 (owned by `specs/005-cli`) and CL-T-30 (owned by `specs/007-mcp`) is listed in
`tasks.md`.

## Known gaps

- The SDKs are hand-written, not generated. Drift from the API is caught by conformance tests against
  `schemas/openapi.json` (every request path, error codes, enums), not by generation; response shapes beyond those
  enums are checked by the lifecycle tests against a real server.

Non-goals and decisions are recorded in `decisions.md`.
