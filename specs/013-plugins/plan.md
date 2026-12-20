# Plan: Plugins

- `crates/compile/src/plugin.rs`, `plugins/avro` reference plugin: schema import
- `crates/compile/src/adapter.rs`, `plugins/gtin` reference plugin: runtime adapters (manifest, grant,
  ABI version 1, limits, strict results)
- `crates/compile/src/plugin_suite.rs`: contract suite, `contractlens plugin test`
- `crates/core/src/plugin_op.rs`: the `plugin` operation and the host interface; no IO in the core
- `crates/verify/src/plugin_ops.rs`: UNKNOWN for every obligation that depends on a plugin
- `crates/cli/src/adapters.rs`, `crates/server/src/plugins.rs`: installation from the project file and the
  server configuration

## State model

<!-- State and threat model added after the implementation (spec §16.3); it describes the current implementation. -->

A plugin is `declared in contractlens.yaml with its sha256 -> loaded (digest checked) -> called in the
sandbox -> output re-validated -> schema IR`. A digest mismatch, an imported host function, running
out of fuel or memory, or output that fails validation stops the import with a typed error. Plugins
keep no state between calls; each call gets a fresh instance.

A runtime adapter is `declared, pinned and granted -> loaded (self-description checked) -> matched against
the plugin nodes of a mapping at type check -> called with a checked operand -> result checked`. All calls of
one verification share a time budget and its cancellation flag.

## Threat model

Rows in [`docs/threat-model.md`](../../docs/threat-model.md): unsafe plugin claims proof, untrusted
input: plugin, guest->host escapes. The attacker is the plugin author, or someone who swaps the module
on disk. Controls: digest pin, import-free modules, fuel and memory caps, host re-validation of the
returned types; opaque parts stay UNKNOWN (`avro_plugin_is_sandboxed_and_pinned`,
`plugin_types_are_revalidated`). Residual risk: a pinned plugin can still map types incorrectly within
the allowed shapes, and a pinned operation can compute a wrong value of the right type.
