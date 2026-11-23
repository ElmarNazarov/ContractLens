# 008-ai-provider: AI mapping suggestions

## Scope

Provider is off by default. When enabled, inputs are redacted (PII annotations dropped, secrets and e-mails masked) and drafts are screened to DSL operations before a human reviews them.

## Requirements

| ID | Requirement | Status |
|---|---|---|
| CL-FR-09 | AI mapping proposals — structured candidate AST + source refs/evidence/questions, typed validation, provider-off mode | covered |
| CL-FR-34 | Provider policy — local/default off, external opt-in redaction, structured outputs and source validation | covered |
| CL-NFR-14 | No leaked raw source info/complement/credentials to AI/output/logs, positive privacy canaries and negative tests | covered |
| CL-T-08 | AI wrong units/source path not auto-approved, reviewer annotations versioned (FR08/09/34) | partial |

## Known gaps

- CL-T-08: Reviewer annotation versioning has no dedicated test.

Non-goals and decisions are recorded in `decisions.md`.
