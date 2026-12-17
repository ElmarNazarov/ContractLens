# 007-mcp: MCP server

## Scope

Official MCP SDK; stdio first, Streamable HTTP with bearer tokens. Tools return job handles and typed results
(declared `outputSchema`, the same object in `structuredContent` and the text fallback); lists are capped and say
so; no tool can approve, publish or reach external systems. Results carry staleness (`stale`, `staleReason`,
`gate`) and what a proof is bound to (semantics, compiler, solver, IR digests, mapping versions).

## Requirements

| ID | Requirement | Status |
|---|---|---|
| CL-FR-33 | MCP — typed read/verify/compile jobs, approval, references, no external calls or production mutation | covered |
| CL-T-30 | REST/CLI/SDK/MCP same auth/jobs/results, no production mutation; UI keyboard (FR31–33) | partial |

## Known gaps

- CL-T-30: UI keyboard check is manual.
- CL-T-30: `scripts/conformance.py` (CLI, REST, both SDKs and MCP on the same example, plus team-mode scopes) is not
  yet a CI step; it needs the CLI and server binaries and node in the python job.
- Tested MCP clients are the MCP Python SDK client in memory, over stdio and over Streamable HTTP; other hosts are
  untested (`integrations/mcp/README.md`).

Non-goals and decisions are recorded in `decisions.md`.
