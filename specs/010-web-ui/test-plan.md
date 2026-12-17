# Test plan: Web UI

> Written after the implementation, to close the SD-03 artifact gap. It is not backdated and does not claim the feature was planned this way before coding.
> Master spec revision: sha256 65e3b1f30f2f. Current status and evidence live in
> `docs/specifications/traceability.yaml` (`python scripts/spec/check.py --rtm md`).

## Strategy

- Node tests in `web/tests/` for the i18n catalogues and mapping helpers; `npx next build` in CI.
- Accessibility and keyboard tests are planned (Playwright + axe) and tracked by the web stream.

## Requirements and their acceptance tests

| Requirement | Kind | Acceptance tests (spec §19) | Where the tests live |
|---|---|---|---|
| CL-FR-32 | acceptance | CL-T-30 | `web/tests/i18n.test.mjs`; `web/app/jobs/[id]/page.tsx`; `web/tests/mapping.test.mjs` |
| CL-NFR-19 | gate / measurement | — | `web/tests/i18n.test.mjs` |

Acceptance tests owned by another feature folder but required here: CL-T-30 (specs/007-mcp).

## Contracts

- REST API v1 consumer (`schemas/openapi.json`)
