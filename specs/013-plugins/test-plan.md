# Test plan: Plugins

> Written after the implementation, to close the SD-03 artifact gap. It is not backdated and does not claim the feature was planned this way before coding.
> Master spec revision: sha256 65e3b1f30f2f. Current status and evidence live in
> `docs/specifications/traceability.yaml` (`python scripts/spec/check.py --rtm md`).

## Strategy

- `crates/cli/tests/plugin.rs` and `crates/compile/tests/plugin_avro.rs` run the Avro reference plugin in the sandbox; CI fails if the plugin module was not built.
- `crates/verify/tests/plugin_ops.rs` uses in-process plugins to show that no plugin, correct or wrong, leads
  to a proof, and that an interrupted one is no evidence.
- `crates/compile/tests/plugin_adapter.rs` runs the adapter host and the contract suite on the reference
  plugins and on modules that misbehave; `crates/cli/tests/plugin_adapter.rs` and
  `crates/server/tests/plugins.rs` cover grants, gates, provenance and start-up.
- Negative cases: unpinned or mismatched digests, plugins returning invalid types (re-validated by the host), ops without an encoder (UNKNOWN).

## Requirements and their acceptance tests

| Requirement | Kind | Acceptance tests (spec §19) | Where the tests live |
|---|---|---|---|
| CL-FR-35 | acceptance | CL-T-31 | `crates/cli/tests/plugin.rs`; `crates/cli/tests/plugin_adapter.rs`; `crates/compile/tests/plugin_adapter.rs`; `crates/server/tests/plugins.rs`; `plugins/gtin/src/lib.rs`; `plugins/avro`; `plugins/avro/src/lib.rs`; `crates/compile/tests/plugin_avro.rs`; `crates/compile/src/plugin.rs` |
| CL-T-31 | acceptance test | validates CL-FR-34, CL-FR-35 | `services/ai-worker/tests/test_worker.py`; `crates/verify/tests/plugin_ops.rs`; `crates/server/tests/plugins.rs`; `crates/cli/tests/plugin.rs`; `crates/compile/src/plugin.rs`; `plugins/avro/src/lib.rs` |

## Contracts

- Plugin manifest and ABI: `crates/compile/src/plugin.rs` (RTM protocol `plugin-abi`)
- Runtime-adapter manifest and ABI version 1: `docs/guides/plugin-adapters.md`, `crates/compile/src/adapter.rs`
