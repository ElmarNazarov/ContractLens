# Test plan: Web UI

> Written after the implementation, to close the SD-03 artifact gap. It is not backdated and does not claim the feature was planned this way before coding.
> Master spec revision: sha256 65e3b1f30f2f. Current status and evidence live in
> `specs/traceability.yaml` (`python scripts/spec/check.py --rtm md`).

## Strategy

- Vitest in `web/tests/unit` (catalogues, view models, components), Playwright with axe in `web/tests/e2e`, and the production build.
- Accessibility and keyboard tests are planned (Playwright + axe) and tracked by the web stream.

## Requirements and their acceptance tests

| Requirement | Kind | Acceptance tests (spec §19) | Where the tests live |
|---|---|---|---|
| CL-FR-32 | acceptance | CL-T-30 | `web/tests/unit/components.test.tsx`; `web/tests/unit/verdict.test.ts`; `web/tests/unit/governance.test.tsx`; `web/tests/unit/contract.test.ts`; `web/tests/unit/access.test.ts`; `web/tests/e2e/screens.spec.ts`; `web/tests/e2e/gov.screens.spec.ts`; `web/tests/unit/flow.test.ts`; `web/tests/unit/flow.components.test.tsx`; `web/tests/e2e/flow.screens.spec.ts`; `web/tests/e2e/walkthrough.spec.ts`; `web/tests/e2e/live.spec.ts`; `web/tests/e2e/team.spec.ts` |
| CL-NFR-19 | gate / measurement | — | `web/tests/unit/i18n.test.ts`; `web/tests/e2e/screens.spec.ts`; `web/tests/e2e/gov.screens.spec.ts`; `web/tests/e2e/flow.screens.spec.ts`; `web/tests/e2e/live.spec.ts`; `web/tests/e2e/team.spec.ts` |

Acceptance tests owned by another feature folder but required here: CL-T-30 (specs/007-mcp).

## Against a running server

- `walkthrough.spec.ts` and `live.spec.ts` use a server in personal mode: drift with a stale proof, compositions that lose a field, are proved, turn stale or have a revoked hop, the field graph of a rejected and a verified mapping, and the local owner's own decisions.
- `team.spec.ts` uses a server in team mode with an Owner, a Developer, a Reviewer and a person outside the project, each with a generated token: reviews and refusals between people, revocation, annotations, settings, service tokens and audit.
- The `*.screens.spec.ts` files keep recorded responses for states that are hard to reach on a server.

## Governance cases

- Positive: a contract edit saved as a revision, a request sent, annotations approved, a policy saved, a token created, the trail exported.
- Denial: the requester's own approval, the server's separation-of-duties refusal shown verbatim, settings without the right to manage, a weakening refused on the mapping screen.
- Missing information: an unknown caller role, a text whose contract cannot be located, a domain rule the server does not compare, audit events not loaded yet.

## Contracts

- REST API v1 consumer (`schemas/openapi.json`)
