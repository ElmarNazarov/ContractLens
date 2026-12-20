# 010-web-ui: Web UI

## Scope

Next.js UI for projects, mappings, verification jobs (verdict strip, obligations, counterexamples), compile and review; English and Russian.

Governance screens:

- Contract editor (`/mappings/{id}/contract`): preserved paths, equivalences and tolerances, loss policy and complement of a revision; what a change weakens compared with the approved version and who may review it; approval history and revocation with a reason.
- Approval requests (`/projects/{id}/approvals`, `/approvals/{id}`): list, request, semantic diff, approve or reject.
- Annotation review (`/projects/{id}/annotations`): propose, approve, reject or revoke annotation sets of a schema revision.
- Project settings (`/projects/{id}/settings`): policy, AI consent, retention, members and roles, service principals, quota.
- Audit (`/projects/{id}/audit`): listing and NDJSON export.

They present CL-FR-01, CL-FR-08, CL-FR-10, CL-FR-18, CL-FR-37 and CL-NFR-17 to people; the server enforces them, and their own feature folders specify them.

## Requirements

| ID | Requirement | Status |
|---|---|---|
| CL-FR-32 | Web UI — mapping/invariant/diagnostic/counterexample/compile/review screens accessible | implemented |
| CL-NFR-19 | Keyboard usability, readable span, graph and counterexample; English/Russian UI | implemented |

## Known gaps

- CL-FR-32: The keyboard-only walkthrough against a real server (web/tests/e2e/walkthrough.spec.ts) is not a CI step yet.
- CL-NFR-19: The keyboard-only walkthrough against a real server is not a CI step yet.
- The API does not report the caller's own id and role. The UI narrows them from the member list and from what the server serves; where that leaves a question open, the control stays enabled, the screen says so, and the server decides.
- An approval request names its target revision but not the mapping; the UI finds the mapping by listing the project's revisions.
- The API has no withdrawal of an approved request and stores no reason for rejecting or revoking an annotation set; the screens say so.
- Audit events can be listed oldest first only.

Non-goals and decisions are recorded in `decisions.md`.
