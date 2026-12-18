# Plan: AI mapping suggestions and repair candidates

- `crates/cli/src/suggest.rs` (`contractlens_engine::suggest`): deterministic candidates for
  every target field (all type-compatible sources in score order, evidence, questions), the
  evidence catalog a model may cite, and the draft renderer.
- `crates/server/src/ai.rs`: consent helper, locality check, daily budget, audit, Rust port of
  the redactor, the suggestion handler (deterministic first, model merge, per-candidate type
  check, scope and weakening checks, pinned draft check, never stored) and the repair handler
  (deterministic templates, model patches, server-side weakening detection, type check, bounded
  dry run, never stored).
- `services/ai-worker`: FastAPI `/health` (provider, locality, external opt-in),
  `/v1/suggest` (re-rank and add; heuristic provider passes deterministic candidates through),
  `/v1/repair` (structured patches from the witness shape), `redact.py`, OpenAI-compatible
  provider with JSON output, key from a file, one opaque 502 for every provider failure.
- `deploy/`: base URL, model, key secret file, external opt-in, local hosts and the per-project
  budget in Helm and Compose.
