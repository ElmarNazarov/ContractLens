<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/banner-dark.svg">
    <img src="docs/assets/banner-light.svg" alt="ContractLens: prove that a data mapping is safe, or see the exact records that break it" width="100%">
  </picture>
</p>

<p align="center">
  <a href="https://github.com/ElmarNazarov/ContractLens/actions/workflows/ci.yml"><img src="https://github.com/ElmarNazarov/ContractLens/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-blue" alt="License: Apache-2.0"></a>
  <img src="https://img.shields.io/badge/Rust-1.100-b7410e?logo=rust" alt="Rust 1.100">
  <img src="https://img.shields.io/badge/solver-Z3_4.13.3-5c4ee5" alt="Solver: Z3 4.13.3">
</p>

<p align="center">
  <a href="#see-it-catch-a-bug">Example</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#how-it-works">How it works</a> ·
  <a href="#what-works-today">Features</a> ·
  <a href="#what-comes-next">Roadmap</a> ·
  <a href="docs/proof-scope.md">What a proof means</a> ·
  <a href="docs/cli.md">CLI reference</a>
</p>

ContractLens checks data mappings between schemas before they reach production. You describe how
records of one schema become records of another; ContractLens asks an SMT solver to prove each
property you care about, or shows two real records that violate it.

- **Real counterexamples.** Every counterexample is replayed by the reference interpreter before you
  see it.
- **Honest unknowns.** Anything outside the certified fragment is `UNKNOWN`. Test results are labelled
  separately and never count as proof.
- **Deployable output.** Accepted mappings compile to a sandboxed WebAssembly adapter with Python and
  TypeScript wrappers, plus a signed contract bundle that can be verified offline.
- **Works with your schemas.** JSON Schema, OpenAPI, GraphQL, PostgreSQL and MySQL DDL, OData and typed
  CSV, with Avro as a sandboxed plugin.

> [!NOTE]
> Ready to try locally or with a team, not yet a GA release.
> See [what works today](#what-works-today) and [what comes next](#what-comes-next).

## See it catch a bug

An ERP order becomes an accounting invoice. `status` is declared as preserved, yet `pending` and
`reserved` both turn into `open`:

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

```console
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

Exit code 3 fails the CI gate. More in [`examples/`](examples): null versus missing, decimal minor
units, list cardinality, OData metadata and multi-hop composition.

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

New to ContractLens? [Your first mapping](docs/guides/first-mapping.md) takes about ten minutes, and the
[documentation index](docs/README.md) has the language reference and the operator guides.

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

## How it works

```mermaid
flowchart LR
  S[Source and target<br/>schemas] --> T[Type check]
  M[Mapping DSL] --> T
  T --> O[Proof obligations]
  O --> Z{Z3}
  Z -->|proved| V[Verified]
  Z -->|model| R[Replay in the<br/>interpreter]
  R -->|reproduced| C[Counterexample]
  R -->|not reproduced| U[Unknown]
  Z -->|timeout or unsupported| U
  V --> W[WASM adapter and<br/>signed bundle]
```

A `PROVED` obligation holds for every value of the declared legal domain under the proof profile
(bounded lists, bounded strings, explicit numeric ranges). The scope, assumptions and approved domain
rules are part of each result. Read [`docs/proof-scope.md`](docs/proof-scope.md) before relying on a
proof.

### Benchmark

[Recorded results](bench/results/results.md) on ContractLensBench, the labelled case set in this
repository, across JSON Schema, OpenAPI, GraphQL, PostgreSQL, MySQL, OData and CSV:

| Cases | Label agreement | False `PROVED` | Validated counterexamples |
|:---:|:---:|:---:|:---:|
| 220 | 220 / 220 | **0** | 93 / 93 |

## What works today

ContractLens is open source and in active development. This is what you can use now:

| You can | With |
|---|---|
| 🔍 **Verify** | Totality, target validity, collisions, round trips, lens laws and your own invariants, each as a separate obligation |
| 🧬 **Model real data** | Exact decimals, missing versus null, units and currencies, tagged unions, lists, lookups and bounded joins |
| 🧩 **Import** | JSON Schema, OpenAPI, GraphQL, SQL DDL, OData and typed CSV, plus Avro as a plugin |
| 🔗 **Compose** | Multi-hop mappings checked end to end, naming the hop that loses information |
| 🌊 **Detect drift** | Schema changes that affect a mapping, with the old proofs marked stale |
| 📦 **Ship** | Sandboxed WebAssembly adapters and Ed25519-signed bundles |
| 🔌 **Extend** | Schema importers and runtime adapters as pinned, sandboxed plugins; a plugin operation is never counted as proved |
| 👥 **Work as a team** | Roles, approvals of weakened contracts, audit export, retention, verified backups, Compose and Helm |

### Interfaces

| Surface | Where | Notes |
|---|---|---|
| CLI | `crates/cli` (`contractlens`) | `init`, `doctor`, `schema inspect`, `mapping suggest`, `check`, `plan`, `verify`, `counterexample`, `results`, `test`, `fixtures export` (validated witnesses as versioned regression fixtures), `compile`, `generate`, `compose`, `drift`, `gate`, `bundle export/verify/replay/keygen`. Exit codes: 0 ok, 2 invalid or policy, 3 violation, 4 inconclusive, 5 infrastructure, 128+n cancelled by a signal; see [`docs/cli.md`](docs/cli.md). |
| REST API v1 | [`schemas/openapi.json`](schemas/openapi.json) | problem+json errors, idempotency keys, cursor pagination and live job events |
| MCP server | [`integrations/mcp`](integrations/mcp) | Typed tools over stdio and authenticated Streamable HTTP |
| SDKs | [`sdk/python`](sdk/python), [`sdk/typescript`](sdk/typescript) | Typed errors and job waiting |
| Web UI | [`web/`](web) | Counterexample lab, drift, composition, field graph, approvals and project settings, in English and Russian |
| CI gates | [`deploy/ci`](deploy/ci) | Templates for GitHub Actions and GitLab CI |
| Plugins | [`plugins/`](plugins) | Guides for [schema importers](docs/guides/plugins.md) and [runtime adapters](docs/guides/plugin-adapters.md) |

## What comes next

These are known gaps, open to contributions. There are no promised dates.

- [ ] **Performance:** published latency and throughput on the reference hardware
- [ ] **Proofs:** joins, time zone conversions and string building, which run but stay `UNKNOWN`
- [ ] **Importers:** nullable list items, character sets and timestamp profiles from source schemas
- [ ] **Units:** a decision on a dedicated type for values with a unit ([ADR-0005](docs/adr/0005-unit-value.md))
- [ ] **Web UI:** live-server browser tests for every screen
- [ ] **First release:** an independent clean install, an external security review and signed binaries

The full list, requirement by requirement, is in
[`traceability.yaml`](docs/specifications/traceability.yaml).

<details>
<summary><b>Repository layout</b></summary>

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

</details>

## Contributing

Ideas, bug reports and pull requests are welcome. Good places to start:

- [Open an issue](https://github.com/ElmarNazarov/ContractLens/issues) with a mapping that ContractLens
  gets wrong or cannot prove.
- Pick an item from [What comes next](#what-comes-next).
- Read [`CONTRIBUTING.md`](CONTRIBUTING.md) for the workflow and local checks.

Please report vulnerabilities as described in [`SECURITY.md`](SECURITY.md), and follow the
[`CODE_OF_CONDUCT.md`](CODE_OF_CONDUCT.md). Coding agents follow [`AGENTS.md`](AGENTS.md).

## License

Apache-2.0, see [`LICENSE`](LICENSE).
