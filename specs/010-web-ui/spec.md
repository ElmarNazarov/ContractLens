# 010-web-ui: Web UI

## Scope

Next.js UI for projects, mappings, verification jobs (verdict strip, obligations, counterexamples), compile and review; English and Russian.

## Requirements

| ID | Requirement | Status |
|---|---|---|
| CL-FR-32 | Web UI — mapping/invariant/diagnostic/counterexample/compile/review screens accessible | implemented |
| CL-NFR-19 | Keyboard usability, readable span, graph and counterexample; English/Russian UI | implemented |

## Known gaps

- CL-FR-32: The keyboard-only walkthrough against a real server (web/tests/e2e/walkthrough.spec.ts) is not a CI step yet.
- CL-NFR-19: The keyboard-only walkthrough against a real server is not a CI step yet.

Non-goals and decisions are recorded in `decisions.md`.
