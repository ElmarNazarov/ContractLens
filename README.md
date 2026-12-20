# ContractLens

ContractLens checks data mappings between schemas before they reach production. You describe how
records of one schema become records of another in a small declarative DSL; ContractLens type-checks
the mapping, states each property you care about as a separate proof obligation, and asks an SMT
solver (Z3) to prove it or produce a counterexample. Every counterexample is replayed by the reference
interpreter before it is shown, and anything outside the certified fragment is reported as UNKNOWN
together with separately labelled test results, never as proved.

Accepted mappings compile to a sandboxed WebAssembly adapter with Python and TypeScript wrappers, and
to a signed contract bundle that can be verified offline.

> Status: pre-release. Partial and unmeasured items are tracked per requirement in
> [`docs/specifications/traceability.yaml`](docs/specifications/traceability.yaml)
> (`python scripts/spec/check.py --report`). No requirement is accepted yet. Acceptance is the
> maintainer's sign-off (spec §16.3). The main open items:
>
> - performance, latency and backup RPO/RTO targets have not been measured on the reference hardware;
> - branch coverage is measured, but most critical module groups are still below the 85% target
>   ([`docs/compatibility.md`](docs/compatibility.md#evidence-behind-this-page));
> - no automated test yet for OIDC against a real identity provider, scheduled retention expiry,
>   worker crash recovery or keyboard accessibility; there is no S3-compatible CAS;
> - open defect: deeply nested YAML (mappings, project files, YAML schemas) crashes the parser
>   process instead of hitting the depth limit ([`SECURITY.md`](SECURITY.md#known-gaps));
> - schema-import plugins only (no runtime-adapter plugins); `keys`/`join` are missing from the DSL;
> - release signing, an independent clean install and maintainer acceptance are still to do
>   ([`docs/guides/install.md`](docs/guides/install.md)).

## What it catches

```yaml
# examples/status-collision/mappings/order-to-invoice.yaml
mode: preserve_selected
preserve: [order_id, status]
mapping:
  order_ref: {op: field, path: order_id}
  currency: {op: field, path: currency}
  total_cents: {op: exact_minor_units, value: {op: field, path: amount}, scale: 2}
  state:
    op: map_enum
    value: {op: field, path: status}
    cases: {pending: open, reserved: open, shipped: done, cancelled: void}
```

```
$ contractlens verify mappings/order-to-invoice.yaml
result f0c91b05588c: REJECTED
solver: z3 4.13.3 (binary)
  PROVED           domain_sat                     15ms
  PROVED           totality                       16ms
  PROVED           target_validity                16ms
  PROVED           collision:order_id             10ms
  COUNTEREXAMPLE   collision:status               32ms
      witness: two legal inputs differ in preserved field 'status' ("reserved" vs "pending") but produce the same target
        input1: {"amount":0.00,"currency":"EUR","order_id":"a","status":"reserved"}
        input2: {"amount":0.00,"currency":"EUR","order_id":"a","status":"pending"}
suggested repairs (review required, then verify again):
  - collision:status: Keep `status` distinguishable: map [reserved, pending] to different target values (extend the target contract or add an approved companion field).
  - collision:status: If the business treats [reserved, pending] as the same `status`, declare that equivalence; a domain reviewer must approve it. [weakens contract: domain reviewer]
summary: 4 proved, 1 counterexample, 0 unknown, 0 not applicable, 0 invalid domain; empirical 0 pass / 0 fail
```

The exit code is 3 (violation), so CI gates fail on it. The six reference examples in [`examples/`](examples) cover enum collisions, null versus missing,
decimal minor units, list cardinality, OData metadata and multi-hop composition.

## Quick start

Requirements: Docker and [`just`](https://github.com/casey/just). The `build`, `test`, `lint`,
`e2e` and `bench` recipes run cargo, Z3, Python and Node inside the pinned toolchain image (build
output goes to the `cl-target` Docker volume), so no host Rust toolchain is needed:

```sh
just image                 # build contractlens-dev:local (Rust 1.100, Z3 4.13.3, Python, Node)
just build                 # workspace + wasm runtime + reference plugin, inside the image
just e2e                   # every example end to end through the CLI, inside the image
```

On Windows without `just`: `./scripts/dcargo.ps1 build --release` and `./scripts/de2e.ps1`.
`just py-test`, `just web` and `just openapi` run on the host and need Python 3.13 and Node 22
there; `py-test` also needs a Linux `contractlens-server` binary (set `CONTRACTLENS_SERVER_BIN`).

With a built CLI on `PATH` (`just build`, or a release archive, see
[`docs/guides/install.md`](docs/guides/install.md)), try the reference example:

<!-- smoke -->
```sh
cd examples/status-collision
contractlens doctor
contractlens verify mappings/order-to-invoice.yaml || test $? -eq 3   # 3: validated counterexample
contractlens verify mappings/order-to-invoice.explicit-loss.yaml       # 0: the approved loss verifies
```

Team stack (API, worker, PostgreSQL, web UI, MCP, AI worker with the provider off):

```sh
sh deploy/compose/init.sh  # generates the secret files locally
docker compose -f deploy/compose/docker-compose.yml up -d --build
```

Kubernetes: [`deploy/helm/contractlens`](deploy/helm/contractlens). Operations (health, alerts,
rotation, upgrade, backup): [runbook](docs/operations/runbook.md),
[configuration](docs/operations/configuration.md), [metrics](docs/operations/metrics.md).

## Interfaces

| Surface | Where | Notes |
|---|---|---|
| CLI | `crates/cli` (`contractlens`) | `init`, `doctor`, `schema import/inspect`, `mapping suggest/inspect`, `check`, `verify`, `counterexample`, `results`, `test`, `fixtures export` (validated witnesses as versioned regression fixtures), `compile`, `generate`, `compose`, `drift`, `gate`, `bundle export/verify/replay`. Exit codes: 0 ok, 2 invalid or policy, 3 violation, 4 inconclusive, 5 infrastructure. |
| REST API v1 | `crates/server` | OpenAPI in [`schemas/openapi.json`](schemas/openapi.json); problem+json errors, idempotency keys, cursor pagination, SSE job events. |
| MCP | `integrations/mcp` | Official MCP SDK, stdio and authenticated Streamable HTTP. |
| SDKs | `sdk/python`, `sdk/typescript` | Typed errors, job waiting. |
| Web UI | `web/` | English and Russian. |
| Benchmark | `bench/`, `contractlens-bench` | 100 labelled cases, see [`bench/README.md`](bench/README.md). |
| Plugins | `plugins/avro`, `crates/compile/src/plugin.rs` | Sandboxed, digest-pinned schema importers. |

## What a proof means

A PROVED obligation holds for every value of the declared legal domain under the proof profile
(bounded lists, bounded strings, explicit numeric ranges). The scope, assumptions and approved domain
rules are part of each result. Read [`docs/proof-scope.md`](docs/proof-scope.md) before relying on a
proof.

## Repository layout

```
crates/core          types, DSL, type checker, IR, interpreter, inverse, lenses
crates/import        JSON Schema, OpenAPI, GraphQL, SQL DDL, OData, CSV, drift
crates/verify        obligations, SMT encoding, solver supervisor, witnesses, repairs
crates/wasm-runtime  interpreter compiled to wasm32 for adapters
crates/compile       WASM host sandbox, wrappers, signed bundles, plugin host
crates/cli           engine library, CLI, benchmark runner
crates/server        REST API, auth, storage, worker
integrations/mcp     MCP server          services/ai-worker  optional suggestion service
sdk/                 Python and TypeScript clients        web/  Next.js UI
deploy/              Docker images, Compose, Helm, CI templates
docs/                Master spec, requirements, traceability, ADRs, guides, CLI reference
specs/               feature folders (spec, plan, tasks, acceptance, decisions, checklist, test plan)
```

## Contributing and security

See [`CONTRIBUTING.md`](CONTRIBUTING.md), [`SECURITY.md`](SECURITY.md) and
[`CODE_OF_CONDUCT.md`](CODE_OF_CONDUCT.md). Agents working in this repository follow
[`AGENTS.md`](AGENTS.md).

## License

Apache-2.0 is proposed in the Master spec and declared in the crate manifests. The license file is
added once the owner approves the choice (a D2 decision, spec §16.4).
