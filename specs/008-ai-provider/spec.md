# 008-ai-provider: AI mapping suggestions and repair candidates

## Scope

The deterministic pipeline works with the model off. `POST /v1/mappings/{id}/suggestions`
returns typed candidates (DSL AST, origin, rank, evidence, source refs, per-candidate type
check), questions and a YAML draft that is a projection of the selected candidates; the draft
is type-checked against the pinned schema revisions and never stored. Deterministic exact and
type-compatible candidates come first (`contractlens_engine::suggest`); with `useModel` the
optional AI worker may re-rank them and add candidates and questions, never drop them, and an
exact deterministic candidate keeps rank 1. Model output is untrusted data: candidates may cite
only evidence the request offered, each is type-checked on its own, a draft naming another
source or target is reported (`SUGGESTION_SCOPE_MISMATCH`), and loss, equivalence, domain,
complement or mode changes are flagged `weakensContract` and never applied.

`POST /v1/verification-jobs/{id}/repairs` returns the deterministic repair templates
(`contractlens_verify::repair::suggest_with`); with `useModel` and an obligation the worker
proposes structured patches from the obligation, redacted schemas, the mapping AST and the
witness shape (never values). The API applies each patch to a copy of the version's mapping,
decides itself whether it weakens the contract (then `reviewerRole: domain_reviewer`),
type-checks it with the version's revision pins and re-verifies it as a bounded dry run. Nothing
is stored; every candidate needs review, approval and a full verification.

Provider policy: off unless the server has an AI worker and the project consents
(`aiConsent`: `off` | `local` | `external`; the legacy boolean `true` reads as `local`). The
worker reports its provider locality on `/health` (a worker that does not counts as external);
an external provider needs both the worker's `CONTRACTLENS_AI_ALLOW_EXTERNAL=1` and project
consent `external`. Schema context is redacted in the API (Rust) and again in the worker
(Python); both implementations are held to `services/ai-worker/tests/fixtures/privacy-canaries.json`.
A per-project daily call budget applies; every attempt, denial and failure is audited with byte
counts and outcome, never content. Provider failures map to one fixed 502.

## Requirements

| ID | Requirement | Status |
|---|---|---|
| CL-FR-09 | AI mapping proposals — structured candidate AST + source refs/evidence/questions, typed validation, provider-off mode | partial |
| CL-FR-34 | Provider policy — local/default off, external opt-in redaction, structured outputs and source validation | partial |
| CL-NFR-14 | No leaked raw source info/complement/credentials to AI/output/logs, positive privacy canaries and negative tests | partial |
| CL-T-08 | AI wrong units/source path not auto-approved, reviewer annotations versioned (FR08/09/34) | partial |

Status here is the implementer's assessment; acceptance is recorded by the maintainer in
`docs/specifications/traceability.yaml`.

## Known gaps

- CL-FR-09: evidence is limited to schema fields, reviewed annotations and the deterministic
  rules; there is no store of approved examples or reviewed documentation to cite (spec §8.3
  "approved examples and optional docs source refs").
- CL-FR-34: the tri-state consent is read here, but setting it after project creation needs the
  `PATCH /v1/projects/{id}` endpoint; until then a project created with
  `aiConsent: true` is `local`. Live compatibility with a real provider is not certified: the
  provider is exercised through `httpx.MockTransport` and a fake worker only.
- CL-NFR-14: field names and enum labels are sent by design; secret and e-mail masking is
  pattern-based. Provider-call metrics are audited per call but not yet exported as
  `contractlens_provider_calls_total` (the audit function in
  `crates/server/src/ai.rs::record` is the hook).
- CL-T-08: reviewer annotations are not versioned as a reviewed annotation set.

Non-goals and decisions are recorded in `decisions.md`.
