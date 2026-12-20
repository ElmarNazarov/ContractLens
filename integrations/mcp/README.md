# ContractLens MCP server

Typed MCP tools over the ContractLens REST API, built on the official MCP Python SDK (`mcp==2.4.0`).

| Tool | Kind | What it does |
|---|---|---|
| `list_projects`, `list_project_contents` | read | projects, schemas and mappings the caller can read (cursor-paginated) |
| `inspect_schema` | read | latest revision, or a dry-run import of candidate text |
| `suggest_mapping` | effect, open-world | typed candidates, questions and a draft (never stored); with `use_model` the redacted structure goes to the AI worker (server provider + project consent covering its local/external locality + daily budget), every attempt audited. Always `reviewRequired: true` |
| `validate_mapping` | read | parse + type-check, nothing stored |
| `generate_obligations` | read | obligations a verification will check |
| `verify_mapping` | job | starts a verification job, returns a handle (same `idempotency_key`, same job) |
| `get_job` | read | state, verdict, narrowed proof scope, `stale`/`staleReason` and `gate` |
| `get_counterexamples` | read | interpreter-validated witnesses, solver and empirical labelled apart |
| `get_proof_scope` | read | per-obligation status and what the result is bound to: semantics, compiler, solver, IR digests, mapping versions, profile, assumptions, staleness |
| `compile_adapter`, `get_artifacts` | job/read | compile a *verified, current* version; artifact refs and digests |
| `check_drift`, `get_drift_check` | job/read | schema drift impact (affected versions' proofs become stale); page through stored changes |
| `compose_contracts` | job | multi-hop verification |
| `export_contract_bundle` | job | signed evidence bundle, returned as id + digest |
| `cancel_job` | effect | idempotent cancellation |

Resources: `contractlens://project/{id}/mapping/{rev}/summary` and `.../evidence` (latest verification job, never a compile job;
UNKNOWN shown verbatim; a stale result shows `STALE: <reason>` next to its verdict; a revoked approval is shown with its reason).

## Results

Every tool declares an `outputSchema` (typed results with the exact status, verdict, job state and job kind enums) and
returns exactly the declared keys: `structuredContent` and the JSON text in `content[0]` are the same object, so hosts that
read only text see the same result.

Lists are capped at 200 items and about 500 KB of JSON per result. A capped list is never cut silently: it carries
`total`, `offset`, `truncated` and `nextOffset` (call the tool again with `offset`) and `ref`, the REST path with
everything. Project contents use cursors (`schemasNextCursor`, `mappingsNextCursor`).

## Approval model

Policy lives in the API: project scopes, roles, approval-before-compile and model opt-in apply whatever the tool hints say.

- `compile_adapter` and `export_contract_bundle` are refused (`APPROVAL_REQUIRED`) unless the mapping version has a
  verified result that is not stale, or an approver granted an explicit override outside MCP (web UI or REST, with an
  authenticated reviewer's token). Text from an agent or a model is never an approval.
- A result made stale by schema drift or a toolchain change keeps its recorded verdict but has `stale: true` and
  `gate.eligible: false`; re-verify before relying on it.
- Suggestions are drafts. They are never applied or approved by a tool.
- Tools never call external applications or write to repositories; ids are opaque (no paths or URLs). The read tools are
  annotated `readOnlyHint`; jobs and `suggest_mapping` are not, so hosts that ask before effectful tools will ask.

## Run

```bash
pip install -e integrations/mcp
# stdio (personal server on loopback, or CONTRACTLENS_API_TOKEN for a team server)
contractlens-mcp --api http://127.0.0.1:8080
# Streamable HTTP: each caller presents a ContractLens API bearer token, which is verified and forwarded
contractlens-mcp --transport streamable-http --api https://contractlens.internal --host 0.0.0.0 --port 8765
```

### Authentication

- stdio: the server process uses `CONTRACTLENS_API_TOKEN` for every call (none against a personal server on loopback).
- Streamable HTTP: every request must carry `Authorization: Bearer <ContractLens API token>`. The MCP server checks the
  token against the API and forwards the caller's own token, so project scopes and roles apply per caller; a missing or
  rejected token gets 401, and so does any token while the API cannot be reached. An MCP session can only be continued
  with the token that opened it.
- The supported flow is a static, per-user ContractLens API token (team mode `auth.tokens`, or a token from your identity
  provider that the API accepts). OAuth discovery, authorization-server metadata and dynamic client registration are not
  supported: no protected-resource metadata is served. (`issuer_url` is a required field of the SDK's auth settings; it is
  set to the API URL but not advertised. `--public-url` is accepted for compatibility and ignored.)

### Host configuration (examples)

stdio host config (example, untested unless listed below):

```json
{"mcpServers": {"contractlens": {"command": "contractlens-mcp", "args": ["--api", "http://127.0.0.1:8080"], "env": {"CONTRACTLENS_API_TOKEN": "<your token>"}}}}
```

Streamable HTTP host config (example, untested unless listed below):

```json
{"mcpServers": {"contractlens": {"type": "http", "url": "http://127.0.0.1:8765/mcp", "headers": {"Authorization": "Bearer <your token>"}}}}
```

### Tested clients

Recorded by `integrations/mcp/tests` against a real `contractlens-server`:

- the MCP Python SDK `Client` (`mcp==2.4.0`) in memory;
- the same client over stdio (`python -m contractlens_mcp.server --api ...`);
- the same client over Streamable HTTP with a bearer token (team mode).

Other hosts (desktop assistants, IDEs) are untested; the snippets above follow the common `mcpServers` format but no
claim is made that a particular host accepts them.

Tests (need a built `contractlens-server`): `CONTRACTLENS_SERVER_BIN=... pytest integrations/mcp`.
