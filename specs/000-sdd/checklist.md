# Review checklist: Spec-driven development process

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

- [x] The gate reads only repository files; it sends nothing over the network.
- [x] The approvals log holds maintainer names and revisions only, no other personal data.
- [x] Threats for this area are listed in `docs/threat-model.md` with a verification test ID or an explicit residual risk.

## Completeness

- [x] Positive, negative, missing-information and denial cases are named in `test-plan.md`.
- [ ] SD-01 is implemented: Constitution is a draft until the owner approves it.
- [ ] SD-03 is implemented: Feature folders were written alongside implementation, not strictly before it. Update: checklist.md, analyze.md and test-plan.md were added to all 14 folders after the fact and are labelled as retroactive.
- [ ] SD-06 is implemented: Branch protection of main with required checks is a repository setting the owner must enable; it cannot be verified from the repository.
- [ ] SD-07 is implemented: scripts/spec/check.py now detects stale evidence, schema violations, duplicate keys and IDs, missing feature artifacts, the §19 FR->CL-T mapping and stages, threat-model coverage and unapproved acceptance (scripts/spec/test_check.py). It stays implemented until the gate has run in CI on main; semantic review stays a human step.
- [ ] SD-08 is implemented: Independent human review is a maintainer step.
- [ ] SD-09 is implemented: Statuses are covered/partial/unmeasured; none is accepted until the maintainer signs off. Update: the RTM now uses the §16.3 vocabulary (covered->verified, partial and unmeasured->implemented); no entry is accepted, and check.py --release fails until every entry is.
- [ ] SD-12 is implemented: uv.lock, rust-toolchain.toml, SHA-pinned actions and digest-pinned CI images make CI repeatable, and Dependabot proposes updates. Base images in deploy/docker are still pinned by tag, not digest, and no maintainer approval of a Master/Constitution revision is recorded in docs/specifications/approvals.md.

## Measurability

- [x] This folder has no numeric NFR target; its acceptance is pass/fail evidence.
