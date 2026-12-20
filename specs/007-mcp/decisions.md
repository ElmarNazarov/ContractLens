# Decisions: MCP server

Reversible defaults chosen during implementation (D0). Architecture decisions live in `docs/adr/`.

- **Typed results.** Every tool returns a `TypedDict` that becomes its `outputSchema`, with the status, verdict, job
  state and job kind enums of the OpenAPI document. Tools build exactly the declared keys, so `structuredContent` and
  the JSON text fallback are the same object.
- **Caps that never cut silently.** Lists are capped at 200 items and about 500 KB of JSON; a capped list reports
  `total`, `offset`, `truncated`, `nextOffset` and the REST `ref` with everything, and at least one item is returned so
  paging always progresses. Drift changes are paged through the read-only `get_drift_check`; project contents use
  cursors per list.
- **Staleness is read, not computed, by MCP.** `get_job` and `get_proof_scope` pass on the server's `stale`,
  `staleReason` and `gate`; older servers' `staleAt` is read as stale. The evidence resource writes `STALE: <reason>`
  next to the verdict and never shows a bare verdict for a stale result.
- **No OAuth discovery.** The HTTP transport accepts a static per-user ContractLens API token, checked against the API
  and forwarded. No protected-resource metadata is served (the API is not an OAuth authorization server); the SDK's
  required `issuer_url` is set but not advertised, and `--public-url` is accepted and ignored for compatibility.
