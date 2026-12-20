# Test plan: MCP server

> Written after the implementation, to close the SD-03 artifact gap. It is not backdated and does not claim the feature was planned this way before coding.
> Master spec revision: sha256 65e3b1f30f2f. Current status and evidence live in
> `docs/specifications/traceability.yaml` (`python scripts/spec/check.py --rtm md`).

## Strategy

- `integrations/mcp/tests/test_tools.py` drives the tools against a real `contractlens-server` binary; CI fails if any test is skipped.
- Negative cases: cross-project resources, unauthenticated Streamable HTTP; denial: no tool approves, publishes or calls external systems.
- `integrations/mcp/tests/test_security.py` drives the Streamable HTTP app in process: denied and malformed tokens, an API
  that cannot vouch for a token, sessions bound to the token that opened them, Host and Origin checks; and the tools
  without a server: opaque ids, escaped cursors, API errors, caps, incomplete records.

## Requirements and their acceptance tests

| Requirement | Kind | Acceptance tests (spec §19) | Where the tests live |
|---|---|---|---|
| CL-FR-33 | acceptance | CL-T-30 | `integrations/mcp/tests/test_tools.py` |
| CL-T-30 | acceptance test | validates CL-FR-31, CL-FR-32, CL-FR-33 | `integrations/mcp/tests/test_tools.py`; `sdk/python/tests/test_sdk.py`; `scripts/e2e.sh` |

## Contracts

- MCP tool set and resources: `integrations/mcp/src/contractlens_mcp/server.py` (RTM protocol `mcp-tools`)
