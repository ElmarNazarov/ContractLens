# Analyze: Python and TypeScript SDKs

> Written after the implementation, to close the SD-03 artifact gap. It is not backdated and does not claim the feature was planned this way before coding.
> Master spec revision: sha256 65e3b1f30f2f. Current status and evidence live in
> `docs/specifications/traceability.yaml` (`python scripts/spec/check.py --rtm md`).

## Orphan and duplicate IDs

None: `python scripts/spec/check.py` fails on orphan RTM entries, unmapped requirements, duplicate IDs in the
defining tables of the Master spec and IDs listed in the wrong feature folder.

## Requirements in scope

None of its own (see `spec.md`).

## Conflicts between the Master spec and the implementation

- Spec §17.2 asks for SDKs generated or validated from OpenAPI; they are hand-written (tracked by the surfaces stream).

## Open assumptions

- This folder owns no requirement ID of its own; CL-FR-31 is traced in specs/005-cli.

## Unresolved items carried by the RTM

None.

Gaps are tracked as tasks, never deleted from the spec (spec §16.3 Converge).
