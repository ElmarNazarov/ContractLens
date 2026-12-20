# Review checklist: <feature title>

## Consistency

- [ ] Every requirement in `spec.md` is in the RTM with this feature folder.
- [ ] No conflict with the Master spec (otherwise listed in `analyze.md`).

## Privacy and security

- [ ] No secrets, sample values or schema text in logs, metrics, prompts or artifacts.
- [ ] Threats are listed in `docs/threat-model.md` with a verification ID or a residual risk.

## Completeness

- [ ] Positive, negative, missing-information and denial cases are in `test-plan.md`.

## Measurability

- [ ] Every numeric target has a reproducible measurement plan and environment profile.
