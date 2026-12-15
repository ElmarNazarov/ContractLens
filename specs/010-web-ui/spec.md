# 010-web-ui: Web UI

## Scope

Next.js UI for projects, mappings, verification jobs (verdict strip, obligations, counterexamples), compile and review; English and Russian.

## Requirements

| ID | Requirement | Status |
|---|---|---|
| CL-FR-32 | Web UI — mapping/invariant/diagnostic/counterexample/compile/review screens accessible | partial |
| CL-NFR-19 | Keyboard usability, readable span, graph and counterexample; English/Russian UI | partial |

## Known gaps

- CL-FR-32: axe and keyboard checks run on every screen with recorded API responses
  (`web/tests/e2e/screens.spec.ts`); the keyboard-only walkthrough against a real server
  (`web/tests/e2e/walkthrough.spec.ts`) is not yet wired into CI.
- CL-NFR-19: no graph view of mappings yet; catalogues, keyboard use and readable spans are tested.

Non-goals and decisions are recorded in `decisions.md`.
