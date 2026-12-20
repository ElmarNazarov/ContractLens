# Review checklist: WASM backend, adapter wrappers and contract bundles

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

- [x] Bundles contain synthetic witnesses and no complements or raw samples by default.
- [x] Threats for this area are listed in `docs/threat-model.md` with a verification test ID or an explicit residual risk.

## Completeness

- [x] Positive, negative, missing-information and denial cases are named in `test-plan.md`.
- [ ] CL-FR-29 is implemented: The WASM runtime digest pin is opt-in: it is enforced only when CONTRACTLENS_RUNTIME_SHA256 is set at run or build time; release builds do not set it, so an unpinned runtime only produces a warning.
- [ ] CL-NFR-09 is implemented: The WASM runtime digest pin is opt-in: it is enforced only when CONTRACTLENS_RUNTIME_SHA256 is set at run or build time; release builds do not set it, so an unpinned runtime only produces a warning.
- [ ] CL-NFR-10 is implemented: Compile time is reported per job but not benchmarked on reference hardware.
- [ ] CL-NFR-11 is implemented: Throughput target (10k 1KiB records/s native) not measured.

## Measurability

- [x] CL-NFR-04 has a reproducible test or measurement artifact
- [ ] CL-NFR-09 has a reproducible test or measurement artifact (The WASM runtime digest pin is opt-in: it is enforced only when CONTRACTLENS_RUNTIME_SHA256 is set at run or build time; release builds do not set it, so an unpinned runtime only produces a warning.)
- [ ] CL-NFR-10 has a reproducible test or measurement artifact (Compile time is reported per job but not benchmarked on reference hardware.)
- [ ] CL-NFR-11 has a reproducible test or measurement artifact (Throughput target (10k 1KiB records/s native) not measured.)
- [x] CL-NFR-12 has a reproducible test or measurement artifact
- [x] CL-NFR-13 has a reproducible test or measurement artifact
