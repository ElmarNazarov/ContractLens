# Documentation

New here? Read the [project README](../README.md), then map your first pair of schemas with
[Your first mapping](guides/first-mapping.md). It takes about ten minutes.

## For users

You write mappings and want to know whether they are safe.

| Page | Use it to |
|---|---|
| [Install](guides/install.md) | get the CLI running |
| [Your first mapping](guides/first-mapping.md) | go from two schemas to a verified adapter |
| [Mapping DSL reference](dsl-reference.md) | look up an operation, a mode, an error or a limit |
| [What a proof covers](proof-scope.md) | understand `PROVED`, `UNKNOWN` and the assumptions behind them |
| [CLI guide](cli.md) | find a command, its exit codes and how stored results go stale |
| [CLI flags](reference/cli.md) | see every option, generated from the binary |
| [Artifact ABI](guides/artifact-abi.md) | call a compiled adapter from your own host |
| [Examples](../examples) | start from a working project |

## For operators

You run the team server.

| Page | Use it to |
|---|---|
| [Install with Compose or Helm](guides/install.md#3-team-stack-with-docker-compose) | deploy the stack |
| [Configuration](operations/configuration.md) | set environment variables and limits |
| [Runbook](operations/runbook.md) | handle health checks, alerts, rotation, backup and restore |
| [Metrics](operations/metrics.md) | build dashboards and alerts |
| [Upgrade and rollback](guides/upgrade.md) | move between versions |
| [Compatibility](compatibility.md) | check which platforms and versions are tested |
| [Threat model](threat-model.md) | see what is defended and what is not |

## For contributors

You change ContractLens or extend it.

| Page | Use it to |
|---|---|
| [Contributing](../CONTRIBUTING.md) | set up, test and open a pull request |
| [Write a schema-import plugin](guides/plugins.md) | support another schema format |
| [Reproduce the benchmark](guides/benchmark.md) | run ContractLensBench and read its results |
| [Architecture decisions](adr) | learn why the design is what it is |
| [RFCs](rfcs/README.md) | propose a change in behaviour |
| [Requirements](../specs/requirements.yaml) and [traceability](../specs/traceability.yaml) | find the requirement behind a feature and its evidence |
| [Feature folders](../specs) | see the plan, tests and known gaps of each feature |
