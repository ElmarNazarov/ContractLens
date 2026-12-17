# 000-sdd: Spec-driven development process

## Scope

Constitution, stable requirement IDs, traceability gate, PR template and agent rules (§16).

## Requirements

| ID | Requirement | Status |
|---|---|---|
| SD-01 | Master revision и Constitution до production implementation; draft не считается approved. | implemented |
| SD-02 | 100% обязательных requirement IDs имеют feature и acceptance test/review criterion; no duplicates, no orphan IDs. | verified |
| SD-03 | готовность feature до coding — spec/clarify/plan/checklist/tasks/analyze; исключение только явно маркированный research spike. | implemented |
| SD-05 | failing/regression tests до исправления; проверены positive, negative, missing info, denial. | verified |
| SD-06 | PR template содержит IDs/spec link/tasks/tests, security impact, contract diff, measured evidence; main protected. | implemented |
| SD-07 | CI check detects missing artifacts, invalid schema, unmapped requirement, stale evidence, unapproved changes; semantic review обязателен дополнительно. | implemented |
| SD-08 | независимый acceptance и review; no skipped failing tests for mandatory scope. | implemented |
| SD-09 | final traceability 100% accepted с фактическими artifacts; no unresolved critical/major gaps. | implemented |
| SD-10 | bug fixes связывать с исходным spec; change behavior requires RFC and test changes before implementation. | verified |
| SD-11 | AI agent работает в разрешённом scope; не отправляет secret, не создаёт remote PR/release без полномочий. | verified |
| SD-12 | аудит revision + approvals, возможность повторить CI по pinned checkout и tooling. | implemented |

## Known gaps

- SD-01: Constitution is a draft until the owner approves it.
- SD-03: Feature folders were written alongside implementation, not strictly before it. Update: checklist.md, analyze.md and test-plan.md were added to all 14 folders after the fact and are labelled as retroactive.
- SD-06: Branch protection of main with required checks is a repository setting the owner must enable; it cannot be verified from the repository.
- SD-07: scripts/spec/check.py now detects stale evidence, schema violations, duplicate keys and IDs, missing feature artifacts, the §19 FR->CL-T mapping and stages, threat-model coverage and unapproved acceptance (scripts/spec/test_check.py). It stays implemented until the gate has run in CI on main; semantic review stays a human step.
- SD-08: Independent human review is a maintainer step.
- SD-09: Statuses are covered/partial/unmeasured; none is accepted until the maintainer signs off. Update: the RTM now uses the §16.3 vocabulary (covered->verified, partial and unmeasured->implemented); no entry is accepted, and check.py --release fails until every entry is.
- SD-12: uv.lock, rust-toolchain.toml, SHA-pinned actions and digest-pinned CI images make CI repeatable, and Dependabot proposes updates. Base images in deploy/docker are still pinned by tag, not digest, and no maintainer approval of a Master/Constitution revision is recorded in docs/specifications/approvals.md.

Non-goals and decisions are recorded in `decisions.md`.
