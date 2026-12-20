# Analyze: WASM backend, adapter wrappers and contract bundles

> Written after the implementation, to close the SD-03 artifact gap. It is not backdated and does not claim the feature was planned this way before coding.
> Master spec revision: sha256 65e3b1f30f2f. Current status and evidence live in
> `docs/specifications/traceability.yaml` (`python scripts/spec/check.py --rtm md`).

## Orphan and duplicate IDs

None: `python scripts/spec/check.py` fails on orphan RTM entries, unmapped requirements, duplicate IDs in the
defining tables of the Master spec and IDs listed in the wrong feature folder.

## Requirements in scope

CL-FR-24, CL-FR-28, CL-FR-29, CL-FR-30, CL-NFR-04, CL-NFR-09, CL-NFR-10, CL-NFR-11, CL-NFR-12, CL-NFR-13, CL-T-23, CL-T-27, CL-T-28, CL-T-29

## Conflicts between the Master spec and the implementation

- Spec CL-FR-29 expects pinned runtimes; the digest pin is opt-in today (RTM gap).

## Open assumptions

- CL-NFR-10 and CL-NFR-11 need the reference machine; no measurement exists.

## Unresolved items carried by the RTM

- CL-FR-29 (implemented): The WASM runtime digest pin is opt-in: it is enforced only when CONTRACTLENS_RUNTIME_SHA256 is set at run or build time; release builds do not set it, so an unpinned runtime only produces a warning.
- CL-NFR-09 (implemented): The WASM runtime digest pin is opt-in: it is enforced only when CONTRACTLENS_RUNTIME_SHA256 is set at run or build time; release builds do not set it, so an unpinned runtime only produces a warning.
- CL-NFR-10 (implemented): Compile time is reported per job but not benchmarked on reference hardware.
- CL-NFR-11 (implemented): Throughput target (10k 1KiB records/s native) not measured.

Gaps are tracked as tasks, never deleted from the spec (spec §16.3 Converge).
