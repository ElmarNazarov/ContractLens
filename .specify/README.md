# .specify: local Spec-Driven Development kit

Spec §16.1 makes GitHub Spec Kit the reference workflow ("pin a compatible version at stage 0; not a
runtime dependency") and allows local templates and scripts that keep the same process when the client is
incompatible. This repository uses the local route:

| Spec Kit step (spec §16.3) | Local artifact | Template |
|---|---|---|
| Constitution | `memory/constitution.md` (draft until the owner approves it, SD-01) | — |
| Specify | `specs/NNN-name/spec.md` | `templates/spec.md` |
| Clarify | `specs/NNN-name/decisions.md` | `templates/decisions.md` |
| Plan | `specs/NNN-name/plan.md` (state model, contracts, ADR links, threat model) | `templates/plan.md` |
| Checklist | `specs/NNN-name/checklist.md` | `templates/checklist.md` |
| Tasks | `specs/NNN-name/tasks.md` | `templates/tasks.md` |
| Analyze | `specs/NNN-name/analyze.md` | `templates/analyze.md` |
| Test plan / acceptance | `specs/NNN-name/test-plan.md`, `acceptance.md` | `templates/test-plan.md`, `templates/acceptance.md` |
| Gate | `python scripts/spec/check.py` (`just spec-check`) | — |

`spec-kit-version` records the Spec Kit release whose step names and artifact set these templates mirror.
Spec Kit itself is not installed, vendored or run by CI; nothing here depends on it at runtime.

Decision status: proposed (D1). Adopting the Spec Kit CLI, or keeping these local templates, is the
maintainer's call; until then `scripts/spec/check.py` enforces the artifact set for every feature folder
(SD-03), whichever route produced it.

New feature: copy `templates/` into `specs/NNN-short-name/`, fill every file before coding (SD-03), add the
requirement IDs to `docs/specifications/traceability.yaml`, and run `python scripts/spec/check.py`.
