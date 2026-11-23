# 007-mcp: MCP server

## Scope

Official MCP SDK; stdio first, Streamable HTTP with bearer tokens. Tools return job handles and typed results; no tool can approve, publish or reach external systems.

## Requirements

| ID | Requirement | Status |
|---|---|---|
| CL-FR-33 | MCP — typed read/verify/compile jobs, approval, references, no external calls or production mutation | covered |
| CL-T-30 | REST/CLI/SDK/MCP same auth/jobs/results, no production mutation; UI keyboard (FR31–33) | partial |

## Known gaps

- CL-T-30: UI keyboard check is manual.

Non-goals and decisions are recorded in `decisions.md`.
