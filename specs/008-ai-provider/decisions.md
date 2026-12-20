# Decisions: AI mapping suggestions and repair candidates

Reversible defaults chosen during implementation (D0). Architecture decisions live in `docs/adr/`.

- The API redacts before the worker does, and the worker redacts again; redaction is idempotent
  (`pii: true` on a field marks an already-redacted type). One canary fixture holds both.
- A worker that does not report its provider locality, or cannot be reached on `/health`,
  counts as external.
- Locality is decided from the provider base URL: loopback, private and link-local addresses,
  single-label hosts, `.svc`, `.cluster.local`, `.internal`, `.local`, `.localhost` and the
  operator's `CONTRACTLENS_AI_LOCAL_HOSTS` are local; everything else is external.
- The model may re-rank deterministic candidates and add its own; exact deterministic
  candidates are pinned at rank 1. The draft selects, per target, the first candidate that
  type-checks on its own (otherwise the top candidate, so the draft's type check reports it).
- Operations that declare loss (`filter`, `fold`) are never accepted from a model.
- Whether a repair patch weakens the contract is decided by the API (mode, loss policy,
  complement, domain and target-domain rules, preserved paths and their equivalences or
  tolerances, loss-declaring mapping entries); the model's own flag can only add.
- Model repair candidates are offered for single-version jobs only (each hop of a composition
  is verified on its own). The dry run uses at most 5 s per obligation, 30 s in total and 200
  samples, and is informational.
- Default budget: 200 model calls per project per UTC day. It is the project quota
  `quotas.maxModelCallsPerDay` (`CONTRACTLENS_MAX_MODEL_CALLS_PER_DAY`, operator override per
  project through `PUT /v1/projects/{id}/quota`), shared by suggestions and repair candidates
  and counted atomically in the project's quota document.
