# Analyze: Obligations, SMT encoding and witness validation

> Written after the implementation, to close the SD-03 artifact gap. It is not backdated and does not claim the feature was planned this way before coding.
> Master spec revision: sha256 65e3b1f30f2f. Current status and evidence live in
> `docs/specifications/traceability.yaml` (`python scripts/spec/check.py --rtm md`).

## Orphan and duplicate IDs

None: `python scripts/spec/check.py` fails on orphan RTM entries, unmapped requirements, duplicate IDs in the
defining tables of the Master spec and IDs listed in the wrong feature folder.

## Requirements in scope

CL-FR-18, CL-FR-19, CL-FR-20, CL-FR-21, CL-FR-22, CL-FR-23, CL-FR-25, CL-FR-27, CL-NFR-01, CL-NFR-03, CL-T-14, CL-T-15, CL-T-16, CL-T-18, CL-T-19, CL-T-20, CL-T-21, CL-T-22, CL-T-24, CL-T-26

## Conflicts between the Master spec and the implementation

- Spec CL-NFR-03 names a string length of 64 in the certified profile; the verifier stream records how string length is bounded in `docs/proof-scope.md`.

## Open assumptions

- A PROVED result is relative to the pinned Z3 4.13.3 and the encoder; no independent proof certificate is checked (spec §8.2).

## Unresolved items carried by the RTM

None.

Gaps are tracked as tasks, never deleted from the spec (spec §16.3 Converge).
