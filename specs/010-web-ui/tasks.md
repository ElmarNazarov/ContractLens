# Tasks: Web UI

| Task | Requirement | Verification |
|---|---|---|
| Implement and test CL-FR-32 | CL-FR-32 | `web/tests/unit/components.test.tsx`; `web/tests/unit/verdict.test.ts`; `web/tests/unit/governance.test.tsx`; `web/tests/unit/contract.test.ts`; `web/tests/unit/access.test.ts`; `web/tests/e2e/screens.spec.ts`; `web/tests/e2e/gov.screens.spec.ts`; `web/tests/e2e/walkthrough.spec.ts` |
| Governance screens against a team-mode server | CL-FR-32, CL-NFR-19 (presents CL-FR-01, CL-FR-08, CL-FR-10, CL-FR-18, CL-FR-37) | `web/tests/e2e/team.spec.ts` |
| Drift, composition and field graph screens | CL-FR-32, CL-NFR-19 (presents CL-FR-25, CL-FR-26, CL-NFR-17) | `web/tests/unit/flow.test.ts`; `web/tests/unit/flow.components.test.tsx`; `web/tests/e2e/flow.screens.spec.ts`; `web/tests/e2e/live.spec.ts` |
| Implement and test CL-NFR-19 | CL-NFR-19 | `web/tests/unit/i18n.test.ts`; `web/tests/e2e/screens.spec.ts` and `web/tests/e2e/gov.screens.spec.ts` (keyboard, axe, en and ru); `web/tests/e2e/walkthrough.spec.ts` |
