# Test plan: AI suggestion provider

> Written after the implementation, to close the SD-03 artifact gap. It is not backdated and does not claim the feature was planned this way before coding.
> Master spec revision: sha256 65e3b1f30f2f. Current status and evidence live in
> `docs/specifications/traceability.yaml` (`python scripts/spec/check.py --rtm md`).

## Strategy

- `services/ai-worker/tests/test_worker.py` covers off-by-default, redaction and draft screening; the server test `model_suggestions_authenticate_to_the_ai_worker` covers the authenticated hop.
- Privacy canaries (CL-NFR-14: a unique description, sample value and token must not reach provider requests, logs or outputs) are tracked by the CL-NFR-14 RTM evidence.
- Negative cases: foreign ops in drafts, hallucinated paths or units; denial: provider calls without consent.
- `services/ai-worker/tests/test_screening.py` covers worker authentication (a configured but empty token file refuses),
  locality and consent combinations, redaction of nested and malformed shapes and its limits, provider timeouts and
  redirects, and malformed or hostile provider answers.

## Requirements and their acceptance tests

| Requirement | Kind | Acceptance tests (spec §19) | Where the tests live |
|---|---|---|---|
| CL-FR-09 | acceptance | CL-T-08 | `services/ai-worker/tests/test_worker.py`; `crates/server/tests/api.rs` |
| CL-FR-34 | acceptance | CL-T-31 | `services/ai-worker/tests/test_worker.py` |
| CL-NFR-14 | gate / measurement | — | `services/ai-worker/tests/test_worker.py`; `crates/core/tests/semantics.rs` |
| CL-T-08 | acceptance test | validates CL-FR-08, CL-FR-09, CL-FR-34 | `services/ai-worker/tests/test_worker.py` |

Acceptance tests owned by another feature folder but required here: CL-T-31 (specs/013-plugins).

## Contracts

- AI worker HTTP interface: `services/ai-worker/src/contractlens_ai/app.py`
- Redaction rules: `services/ai-worker/src/contractlens_ai/redact.py`
