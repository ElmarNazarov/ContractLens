# Test plan: Command-line interface

> Written after the implementation, to close the SD-03 artifact gap. It is not backdated and does not claim the feature was planned this way before coding.
> Master spec revision: sha256 65e3b1f30f2f. Current status and evidence live in
> `docs/specifications/traceability.yaml` (`python scripts/spec/check.py --rtm md`).

## Strategy

- End-to-end CLI runs over every example in `scripts/e2e.sh` asserting the documented exit codes.
- `scripts/smoke-portable.sh` / `.ps1` run the same smoke (doctor, status-collision exit 3, explicit-loss exit 0, bundle keygen/export/verify) on macOS arm64 and Windows in CI.
- `docs/reference/cli.md` is regenerated from the binary's `--help` and diffed in CI.

## Requirements and their acceptance tests

| Requirement | Kind | Acceptance tests (spec §19) | Where the tests live |
|---|---|---|---|
| CL-FR-31 | acceptance | CL-T-30 | `scripts/e2e.sh`; `crates/server/tests/api.rs`; `sdk/python/tests/test_sdk.py`; `sdk/typescript/test/sdk.test.mjs` |

Acceptance tests owned by another feature folder but required here: CL-T-30 (specs/007-mcp).

## Contracts

- Exit codes 0/2/3/4/5 (RTM protocol `cli-exit-codes`)
- `docs/reference/cli.md` (generated flag reference)
