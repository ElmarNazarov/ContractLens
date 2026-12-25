# Analyze: Command-line interface

> Written after the implementation, to close the SD-03 artifact gap. It is not backdated and does not claim the feature was planned this way before coding.
> Master spec revision: sha256 65e3b1f30f2f. Current status and evidence live in
> `specs/traceability.yaml` (`python scripts/spec/check.py --rtm md`).

## Orphan and duplicate IDs

None: `python scripts/spec/check.py` fails on orphan RTM entries, unmapped requirements, duplicate IDs in the
defining tables of the Master spec and IDs listed in the wrong feature folder.

## Requirements in scope

CL-FR-31

## Conflicts between the Master spec and the implementation

- None known. A signal cancels with 128+n as spec §17.1 asks (`docs/cli.md`, `crates/cli/tests/cancel.rs`).

## Open assumptions

- macOS and Windows are smoke-tested, not certified (docs/compatibility.md).

## Unresolved items carried by the RTM

None.

Gaps are tracked as tasks, never deleted from the spec (spec §16.3 Converge).
