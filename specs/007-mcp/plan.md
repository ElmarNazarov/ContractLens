# Plan: MCP server

- `integrations/mcp/src/contractlens_mcp/server.py`

## State model

<!-- State and threat model added after the implementation (spec §16.3); it describes the current implementation. -->

The MCP server keeps no state of its own. Each tool call becomes one REST call with the caller's API
token, so job and mapping states are those of the REST API (see `specs/006-server-api/plan.md`).

- stdio transport: the token comes from `CONTRACTLENS_API_TOKEN` of the local process.
- Streamable HTTP transport: every request carries a bearer token, checked against the API before any
  tool runs (`test_streamable_http_requires_api_token`). The token is kept per request in a context
  variable and never shared between sessions.
- Tool annotations mark read-only tools. The job tools create jobs but never approve or publish.

## Threat model

Rows in [`docs/threat-model.md`](../../docs/threat-model.md): cross-project artifact access, IDOR,
credential leakage, prompt injection. The attacker is an MCP client, or an agent steered by prompt
injection that asks for another project's resources or tries to approve. Controls: the REST API
enforces authorization (`test_resource_rejects_cross_project`), no approval tool exists, and the
resource size limits are `MAX_ITEMS` and `MAX_TEXT`. Residual risk: a client that holds an operator
token can do whatever that token allows. Scope tokens narrowly.
