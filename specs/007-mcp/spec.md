# 007-mcp: MCP server

## Scope

Official MCP SDK; stdio first, Streamable HTTP with bearer tokens. Tools return job handles and typed results
(declared `outputSchema`, the same object in `structuredContent` and the text fallback); lists are capped and say
so; no tool can approve, publish or reach external systems. Results carry staleness (`stale`, `staleReason`,
`gate`) and what a proof is bound to (semantics, compiler, solver, IR digests, mapping versions).

## Requirements

| ID | Requirement | Status |
|---|---|---|
| CL-FR-33 | MCP — typed read/verify/compile jobs, approval, references, no external calls or production mutation | verified |
| CL-T-30 | REST/CLI/SDK/MCP same auth/jobs/results, no production mutation; UI keyboard (FR31–33) | implemented |

## Known gaps

- CL-T-30: The newer web screens are tested with recorded responses, not against a live server.

Non-goals and decisions are recorded in `decisions.md`.
