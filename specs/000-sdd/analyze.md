# Analyze: Spec-driven development process

> Written after the implementation, to close the SD-03 artifact gap. It is not backdated and does not claim the feature was planned this way before coding.
> Master spec revision: sha256 65e3b1f30f2f. Current status and evidence live in
> `docs/specifications/traceability.yaml` (`python scripts/spec/check.py --rtm md`).

## Orphan and duplicate IDs

None: `python scripts/spec/check.py` fails on orphan RTM entries, unmapped requirements, duplicate IDs in the
defining tables of the Master spec and IDs listed in the wrong feature folder.

## Requirements in scope

SD-01, SD-02, SD-03, SD-05, SD-06, SD-07, SD-08, SD-09, SD-10, SD-11, SD-12

## Conflicts between the Master spec and the implementation

- Spec §16.3 names the statuses planned…blocked; until this change the RTM used covered/partial/unmeasured. The RTM now uses the §16.3 vocabulary (covered→verified, partial→implemented, unmeasured→implemented with `measurement: unmeasured`); the maintainer should confirm the mapping.
- Spec §16.1 asks to pin a compatible GitHub Spec Kit version; the repository uses local templates instead (`.specify/README.md`). Adopting Spec Kit is a D1 decision for the maintainer.

## Open assumptions

- Per-requirement staleness is keyed on the requirement text digest plus the whole-spec digest; a spec edit outside requirement rows still marks the RTM stale until `--stamp` is run after the evidence was rerun.
- Branch protection (SD-06 'main protected') is a repository setting outside the repository and is not verified here.

## Unresolved items carried by the RTM

- SD-01 (implemented): Constitution is a draft until the owner approves it.
- SD-03 (implemented): Feature folders were written alongside implementation, not strictly before it. Update: checklist.md, analyze.md and test-plan.md were added to all 14 folders after the fact and are labelled as retroactive.
- SD-06 (implemented): Branch protection of main with required checks is a repository setting the owner must enable; it cannot be verified from the repository.
- SD-07 (implemented): scripts/spec/check.py now detects stale evidence, schema violations, duplicate keys and IDs, missing feature artifacts, the §19 FR->CL-T mapping and stages, threat-model coverage and unapproved acceptance (scripts/spec/test_check.py). It stays implemented until the gate has run in CI on main; semantic review stays a human step.
- SD-08 (implemented): Independent human review is a maintainer step.
- SD-09 (implemented): Statuses are covered/partial/unmeasured; none is accepted until the maintainer signs off. Update: the RTM now uses the §16.3 vocabulary (covered->verified, partial and unmeasured->implemented); no entry is accepted, and check.py --release fails until every entry is.
- SD-12 (implemented): uv.lock, rust-toolchain.toml, SHA-pinned actions and digest-pinned CI images make CI repeatable, and Dependabot proposes updates. Base images in deploy/docker are still pinned by tag, not digest, and no maintainer approval of a Master/Constitution revision is recorded in docs/specifications/approvals.md.

Gaps are tracked as tasks, never deleted from the spec (spec §16.3 Converge).
