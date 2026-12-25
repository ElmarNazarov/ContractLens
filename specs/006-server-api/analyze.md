# Analyze: REST API v1, jobs and governance

> Written after the implementation, to close the SD-03 artifact gap. It is not backdated and does not claim the feature was planned this way before coding.
> Master spec revision: sha256 65e3b1f30f2f. Current status and evidence live in
> `specs/traceability.yaml` (`python scripts/spec/check.py --rtm md`).

## Orphan and duplicate IDs

None: `python scripts/spec/check.py` fails on orphan RTM entries, unmapped requirements, duplicate IDs in the
defining tables of the Master spec and IDs listed in the wrong feature folder.

## Requirements in scope

CL-FR-01, CL-FR-10, CL-FR-37, CL-NFR-15, CL-NFR-16, CL-NFR-17, CL-T-01, CL-T-09, CL-T-33, SD-04

## Conflicts between the Master spec and the implementation

- Spec §17.4 names a private S3-compatible CAS for the team profile; the CAS is a filesystem volume (CL-FR-38 gap).

## Open assumptions

- CL-NFR-15 latency needs a load test on the reference cluster; none was run.

## Unresolved items carried by the RTM

- CL-FR-37 (implemented): Audit export and approval revocation exist; scheduled retention expiry of evidence (30d/7d/90d defaults) is not automated yet.
- CL-NFR-15 (implemented): Latency under 50 concurrent clients not load-tested.
- CL-NFR-16 (verified): CI kills the worker container of a Compose stack during a job; the job finishes on the second attempt after its lease (120 s) lapses (`scripts/ops/worker_crash.py`).
- CL-T-33 (verified): Worker recovery as for CL-NFR-16; retention expiry in `crates/server/tests/retention.rs`.
- SD-04 (implemented): The previous release's contracts are not compared automatically for breaking changes: v1 stays additive by review of the schemas/ diff.

Gaps are tracked as tasks, never deleted from the spec (spec §16.3 Converge).
