# ContractLens MCP server

Typed MCP tools over the ContractLens REST API, built on the official MCP Python SDK (`mcp==2.4.0`).

| Tool | Kind | What it does |
|---|---|---|
| `list_projects`, `list_project_contents` | read | projects, schemas and mappings the caller can read |
| `inspect_schema` | read | latest revision, or a dry-run import of candidate text |
| `suggest_mapping` | effect, open-world | typed candidates, questions and a draft (never stored); with `use_model` the redacted structure goes to the AI worker (server provider + project consent covering its local/external locality + daily budget), every attempt audited |
| `validate_mapping` | read | parse + type-check, nothing stored |
| `generate_obligations` | read | obligations a verification will check |
| `verify_mapping` | job | starts a verification job, returns a handle |
| `get_job`, `get_counterexamples`, `get_proof_scope` | read | status (with any narrowed proof scope), validated witnesses, exact proof scope |
| `compile_adapter`, `get_artifacts` | job/read | compile a *verified* version; artifact refs and digests |
| `check_drift`, `compose_contracts` | job | schema drift impact; multi-hop verification |
| `export_contract_bundle` | job | signed evidence bundle, returned as id + digest |
| `cancel_job` | effect | idempotent cancellation |

Resources: `contractlens://project/{id}/mapping/{rev}/summary` and `.../evidence` (latest verification job, never a compile job;
UNKNOWN shown verbatim; a revoked approval is shown with its reason).

Policy lives in the API: project scopes, roles, approval-before-compile and model opt-in apply whatever the
tool hints say. Tools never call external applications or write to repositories; ids are opaque (no paths/URLs).

## Run

```bash
pip install -e integrations/mcp
# stdio (personal server on loopback, or CONTRACTLENS_API_TOKEN for a team server)
contractlens-mcp --api http://127.0.0.1:8080
# Streamable HTTP: each caller presents a ContractLens API bearer token, which is verified and forwarded
contractlens-mcp --transport streamable-http --api https://contractlens.internal --port 8765 --public-url https://mcp.internal/mcp
```

Claude Desktop / other stdio hosts:

```json
{"mcpServers": {"contractlens": {"command": "contractlens-mcp", "args": ["--api", "http://127.0.0.1:8080"]}}}
```

Tests (need a built `contractlens-server`): `CONTRACTLENS_SERVER_BIN=... pytest integrations/mcp`.
