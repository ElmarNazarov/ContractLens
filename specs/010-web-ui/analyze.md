# Analyze: Web UI

> Written after the implementation, to close the SD-03 artifact gap. It is not backdated and does not claim the feature was planned this way before coding.
> Master spec revision: sha256 65e3b1f30f2f. Current status and evidence live in
> `docs/specifications/traceability.yaml` (`python scripts/spec/check.py --rtm md`).

## Orphan and duplicate IDs

None: `python scripts/spec/check.py` fails on orphan RTM entries, unmapped requirements, duplicate IDs in the
defining tables of the Master spec and IDs listed in the wrong feature folder.

## Requirements in scope

CL-FR-32, CL-NFR-19

## Conflicts between the Master spec and the implementation

- Spec §6 names Vitest/Playwright and TanStack Query; the UI uses node:test (tracked by the web stream).

## Open assumptions

- Screens were checked by hand; that is not automated evidence.

## Unresolved items carried by the RTM

- CL-FR-32 (implemented): Screens checked by hand in a browser; no automated accessibility (axe) or keyboard-navigation test yet.
- CL-NFR-19 (implemented): English/Russian catalogues are checked; keyboard usability is not tested automatically.

Gaps are tracked as tasks, never deleted from the spec (spec §16.3 Converge).
