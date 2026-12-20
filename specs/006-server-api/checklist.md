# Review checklist: REST API v1, jobs and governance

> Written after the implementation, to close the SD-03 artifact gap. It is not backdated and does not claim the feature was planned this way before coding.
> Master spec revision: sha256 65e3b1f30f2f. Current status and evidence live in
> `docs/specifications/traceability.yaml` (`python scripts/spec/check.py --rtm md`).

Ticked items were checked against the repository on the date above; open items name the RTM entry that
tracks them. Ticking an item is not acceptance (constitution §9).

## Consistency

- [x] Every requirement listed in `spec.md` is assigned to this folder in the RTM (`check.py`).
- [x] Every requirement has a task row in `tasks.md` and a row in `test-plan.md` (`check.py`).
- [x] FR entries list the acceptance tests of spec §19 (`check.py`).
- [ ] No known conflict between the Master spec and the implementation (see `analyze.md`).

## Privacy and security

- [x] Operators can cancel jobs without reading payloads.
- [x] Metrics and logs must not carry schema text, sample values or project names (spec §11, §17.3).
- [x] Threats for this area are listed in `docs/threat-model.md` with a verification test ID or an explicit residual risk.

## Completeness

- [x] Positive, negative, missing-information and denial cases are named in `test-plan.md`.
- [ ] CL-FR-37 is implemented: Audit export and approval revocation exist; scheduled retention expiry of evidence (30d/7d/90d defaults) is not automated yet.
- [ ] CL-NFR-15 is implemented: Latency under 50 concurrent clients not load-tested.
- [ ] CL-NFR-16 is implemented: Leases (120 s) with heartbeat and retry are implemented; a crash/restart recovery test is not automated.
- [ ] CL-T-33 is implemented: Worker restore and retention expiry are not tested automatically.
- [ ] SD-04 is implemented: crates/server/tests/openapi.rs checks live responses for a subset of the documented operations only; the JSON Schemas listed in spec §10 (schema-ir, mapping, loss, obligation, result, bundle) are not published under schemas/.

## Measurability

- [ ] CL-NFR-15 has a reproducible test or measurement artifact (Latency under 50 concurrent clients not load-tested.)
- [ ] CL-NFR-16 has a reproducible test or measurement artifact (Leases (120 s) with heartbeat and retry are implemented; a crash/restart recovery test is not automated.)
- [x] CL-NFR-17 has a reproducible test or measurement artifact
