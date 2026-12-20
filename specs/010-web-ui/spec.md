# 010-web-ui: Web UI

## Scope

Next.js UI for projects, mappings, verification jobs (verdict strip, obligations, counterexamples), compile and review, schema drift, multi-hop compositions and the mapping field graph; English and
Russian.

## Analysis screens

- Drift (`/projects/{id}/drift`, `/drift/{id}`): compare two revisions of a schema; changes by
  severity with exact before/after values; per affected mapping version its status, the results
  the check marked stale, and the impacted fields, obligations and mapping nodes. Lists are paged.
- Composition (`/projects/{id}/compositions`, `/compositions/{id}`): an ordered chain of 2 to 8
  approved mapping versions; end-to-end obligations; the hop at which a preserved field is lost or
  a legal input fails, with the replayed counterexample.
- Field graph (`/versions/{id}/graph`): source-to-target dependencies of a mapping version, the
  state of every source field, and tables with the same content. A field is "preserved" only with
  a current PROVED collision obligation in no narrowed scope.

These screens also present CL-FR-25, CL-FR-26 and CL-NFR-17, which other feature folders own.

## Requirements

| ID | Requirement | Status |
|---|---|---|
| CL-FR-32 | Web UI — mapping/invariant/diagnostic/counterexample/compile/review screens accessible | implemented |
| CL-NFR-19 | Keyboard usability, readable span, graph and counterexample; English/Russian UI | implemented |

## Known gaps

- CL-FR-32: The keyboard-only walkthrough against a real server (web/tests/e2e/walkthrough.spec.ts) is not a CI step yet.
- CL-NFR-19: The keyboard-only walkthrough against a real server is not a CI step yet.

Non-goals and decisions are recorded in `decisions.md`.
