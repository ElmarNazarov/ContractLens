# Analyze: Schema import

> Written after the implementation, to close the SD-03 artifact gap. It is not backdated and does not claim the feature was planned this way before coding.
> Master spec revision: sha256 65e3b1f30f2f. Current status and evidence live in
> `docs/specifications/traceability.yaml` (`python scripts/spec/check.py --rtm md`).

## Orphan and duplicate IDs

None: `python scripts/spec/check.py` fails on orphan RTM entries, unmapped requirements, duplicate IDs in the
defining tables of the Master spec and IDs listed in the wrong feature folder.

## Requirements in scope

CL-FR-02, CL-FR-03, CL-FR-04, CL-FR-05, CL-FR-06, CL-FR-26, CL-NFR-02, CL-T-02, CL-T-03, CL-T-04, CL-T-05, CL-T-06, CL-T-25

## Conflicts between the Master spec and the implementation

- CL-NFR-02 is verified in the RTM, but a JSON Schema or OpenAPI document in YAML with deep block nesting aborts the importer process with a stack overflow (the same `srcmap::parse` defect as in 001-core-semantics). `crates/import/tests/fuzz_parsers.rs::deep_yaml_nesting_is_rejected_without_crashing` fails until it is fixed; the RTM status should return to implemented until then.
- Spec CL-NFR-02 names a default of 1000 nodes; whether every importer enforces it before parsing is tracked by the importer stream (see the RTM entry).

## Open assumptions

- Schema inference from samples is a hypothesis that a reviewer confirms (spec §2).

## Unresolved items carried by the RTM

None.

Gaps are tracked as tasks, never deleted from the spec (spec §16.3 Converge).
