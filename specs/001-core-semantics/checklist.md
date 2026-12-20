# Review checklist: Canonical types, mapping DSL, type checker, IR and interpreter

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

- [x] Complements are denied by default and PII fields need an explicit approval (CL-FR-17).
- [x] Diagnostics carry spans and paths, not sample values.
- [x] Threats for this area are listed in `docs/threat-model.md` with a verification test ID or an explicit residual risk.

## Completeness

- [x] Positive, negative, missing-information and denial cases are named in `test-plan.md`.
- [ ] CL-FR-07 is implemented: UnitValue is modelled as a Decimal plus a unit/dimension annotation, not a distinct type; TaggedUnion is imported as opaque (proofs over it are UNKNOWN).
- [ ] CL-FR-08 is implemented: Annotation sets are applied only when their schema digest matches; there is no dedicated automated test for annotation versioning.
- [ ] CL-FR-15 is implemented: keys/join with declared bounds (spec §2 support matrix, DSL row) is not implemented; the DSL offers vmap, split, filter and fold only.
- [ ] CL-NFR-07 is implemented: p95 on the 8 vCPU / 32 GiB reference machine was not measured.

## Measurability

- [ ] CL-NFR-07 has a reproducible test or measurement artifact (p95 on the 8 vCPU / 32 GiB reference machine was not measured.)
