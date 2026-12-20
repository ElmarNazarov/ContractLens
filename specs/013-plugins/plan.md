# Plan: Schema-import plugins

- `crates/compile/src/plugin.rs`, `plugins/avro` reference plugin

## State model

<!-- State and threat model added after the implementation (spec §16.3); it describes the current implementation. -->

A plugin is `declared in contractlens.yaml with its sha256 -> loaded (digest checked) -> called in the
sandbox -> output re-validated -> schema IR`. A digest mismatch, an imported host function, running
out of fuel or memory, or output that fails validation stops the import with a typed error. Plugins
keep no state between calls; each call gets a fresh instance.

## Threat model

Rows in [`docs/threat-model.md`](../../docs/threat-model.md): unsafe plugin claims proof, untrusted
input: plugin, guest->host escapes. The attacker is the plugin author, or someone who swaps the module
on disk. Controls: digest pin, import-free modules, fuel and memory caps, host re-validation of the
returned types; opaque parts stay UNKNOWN (`avro_plugin_is_sandboxed_and_pinned`,
`plugin_types_are_revalidated`). Residual risk: a pinned plugin can still map types incorrectly within
the allowed shapes. Runtime-adapter plugins are not implemented.
