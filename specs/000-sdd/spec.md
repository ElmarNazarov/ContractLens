# 000-sdd: Spec-driven development process

## Scope

Constitution, stable requirement IDs, traceability gate, PR template and agent rules (§16).

## Requirements

| ID | Requirement | Status |
|---|---|---|
| SD-01 | Master revision и Constitution до production implementation; draft не считается approved. | partial |
| SD-02 | 100% обязательных requirement IDs имеют feature и acceptance test/review criterion; no duplicates, no orphan IDs. | covered |
| SD-03 | готовность feature до coding — spec/clarify/plan/checklist/tasks/analyze; исключение только явно маркированный research spike. | partial |
| SD-05 | failing/regression tests до исправления; проверены positive, negative, missing info, denial. | covered |
| SD-06 | PR template содержит IDs/spec link/tasks/tests, security impact, contract diff, measured evidence; main protected. | covered |
| SD-07 | CI check detects missing artifacts, invalid schema, unmapped requirement, stale evidence, unapproved changes; semantic review обязателен дополнительно. | covered |
| SD-08 | независимый acceptance и review; no skipped failing tests for mandatory scope. | partial |
| SD-09 | final traceability 100% accepted с фактическими artifacts; no unresolved critical/major gaps. | partial |
| SD-10 | bug fixes связывать с исходным spec; change behavior requires RFC and test changes before implementation. | covered |
| SD-11 | AI agent работает в разрешённом scope; не отправляет secret, не создаёт remote PR/release без полномочий. | covered |
| SD-12 | аудит revision + approvals, возможность повторить CI по pinned checkout и tooling. | covered |

## Known gaps

- SD-01: Constitution is a draft until the owner approves it.
- SD-03: Feature folders were written alongside implementation, not strictly before it.
- SD-08: Independent human review is a maintainer step.
- SD-09: Statuses are covered/partial/unmeasured; none is accepted until the maintainer signs off.

Non-goals and decisions are recorded in `decisions.md`.
